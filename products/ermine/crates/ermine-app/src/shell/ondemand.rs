//! The bundled `ermine-extras` runs only while it is used (`ermine_core::ondemand`).
//!
//! At startup (`extras_setup`) its manifest, which `cargo xtask bundle` writes next to the
//! resources, becomes placeholder commands (the same specs, tagged [`EXTRAS_TAG`]) and the
//! default bindings where the keys are free. Invoking a placeholder starts the script with
//! `--idle-exit` and queues the invocation; the script's `command.register` replaces the
//! placeholder and the queued invocations are forwarded to it (`extras_registered`). A
//! `command.run` that invoked one waits for it under a shell key `(0, id)`, rekeyed to the
//! script's request once forwarded. When the script exits its connection takes its commands
//! along (`rpc_disconnected`) and the placeholders come back (`extras_placeholders`); an
//! invocation it never answered is queued again for the next process. The script's own
//! `keys.bind` (`if_unbound`) finds the keys bound already, so the bindings stay put.

use super::*;
use ermine_core::ondemand::{Manifest, START_TIMEOUT, Starter};
use ermine_core::runner::Invocation;

/// The `remote` tag of a placeholder.
pub(super) const EXTRAS_TAG: &str = "ondemand:ermine-extras";

/// What a queued invocation needs: itself, and the `command.run` waiting for it (a shell
/// key `(0, id)`), if any.
type Queued = (Invocation, Option<u64>);

pub struct Extras {
    program: String,
    manifest: Manifest,
    starter: Starter<Queued>,
}

impl Shell {
    /// `startup` runs no `ermine-extras` of its own and the bundle has one: with its
    /// manifest, placeholders now and the process on first use; without (a bundle older
    /// than its manifest, a copied binary), the process now, as a `startup` entry.
    /// Returns the program to start now.
    pub(super) fn extras_setup(&mut self, program: String) -> Option<String> {
        let path = crate::plugin_dirs()
            .0
            .parent()
            .map(|r| r.join("ermine-extras.json"))?;
        let manifest = match std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|t| Manifest::parse(&t))
        {
            Ok(m) => m,
            Err(e) => {
                tracing::info!(
                    "{}: {e}; ermine-extras starts now, not on first use",
                    path.display()
                );
                return Some(program);
            }
        };
        tracing::debug!(
            commands = manifest.commands.len(),
            "ermine-extras starts on first use"
        );
        self.extras = Some(Extras {
            program,
            manifest,
            starter: Starter::default(),
        });
        self.extras_placeholders(true);
        None
    }

    /// Register every manifest command nothing registers now; with `bind` (at startup) also
    /// bind its keys where they are free. Runs whenever a script's commands went: the
    /// placeholder bindings outlive the script (its own `keys.bind` found them taken), and
    /// binding again later would undo an `:unbind` of the session.
    pub(super) fn extras_placeholders(&mut self, bind: bool) {
        let Some(x) = &self.extras else {
            return;
        };
        let mut specs = Vec::new();
        for params in &x.manifest.commands {
            let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
            if self.core.registry.get(name).is_some() {
                continue;
            }
            match rpc::spec_from_json(params, 0) {
                Ok(mut spec) => {
                    spec.remote = Some(EXTRAS_TAG.to_string());
                    specs.push(spec);
                }
                Err(e) => tracing::warn!("ermine-extras manifest: {name}: {}", e.message),
            }
        }
        let bindings = if bind {
            x.manifest.bindings.clone()
        } else {
            Vec::new()
        };
        for spec in specs {
            self.core.registry.register(spec);
        }
        let mut bound = false;
        for b in &bindings {
            bound |= self.bind_if_unbound(&b.mode, &b.key, &b.command);
        }
        if bound {
            self.core.apply_config();
        }
    }

    /// Bind `key` in `mode` for the session (`Scope::Temp`) unless something binds it
    /// already. True when it bound.
    pub(super) fn bind_if_unbound(&mut self, mode: &str, key: &str, command: &str) -> bool {
        let Ok(seq) = KeySequence::parse(key) else {
            return false;
        };
        let taken = self
            .core
            .modeman
            .config()
            .bindings_for(mode)
            .any(|(k, _)| *k == seq);
        if !taken {
            self.core.config.bind(mode, key, Some(command), Scope::Temp);
        }
        !taken
    }

    /// A placeholder was invoked: queue it, starting the script when none runs.
    pub(super) fn extras_invoke(&mut self, inv: Invocation) {
        // A `command.run` running now waits for the script's answer.
        let waiter = (!self.rpc_capture.is_empty()).then(|| {
            self.next_search_waiter += 1;
            self.rpc_inflight.push((0, self.next_search_waiter));
            self.next_search_waiter
        });
        self.extras_queue(inv, waiter);
    }

    fn extras_queue(&mut self, inv: Invocation, waiter: Option<u64>) {
        let Some(x) = self.extras.as_mut() else {
            return;
        };
        let name = inv.name.clone();
        if x.starter.invoke(&name, (inv, waiter), Instant::now()) {
            self.extras_start();
        }
    }

    fn extras_start(&mut self) {
        let Some(x) = &self.extras else {
            return;
        };
        let idle = ermine_core::ondemand::idle_exit(
            std::env::var("ERMINE_EXTRAS_IDLE_SECS").ok().as_deref(),
        );
        tracing::info!(
            idle_secs = idle.as_secs(),
            "starting ermine-extras on first use"
        );
        let started = self.start_script(
            x.program.clone(),
            vec!["--idle-exit".into(), idle.as_secs().to_string()],
            Box::new(|s, code| s.extras_exited(code)),
        );
        if let Err(e) = started {
            self.extras_fail_all(e);
        }
    }

    /// The script's process ended: start the next one for invocations that came while it
    /// went, or fail them when it never registered.
    fn extras_exited(&mut self, code: Option<i32>) {
        tracing::info!(?code, "ermine-extras exited");
        if code.is_some_and(|c| c != 0) {
            self.error(format!(
                "ermine-extras exited with status {}",
                code.unwrap_or_default()
            ));
        }
        self.extras_placeholders(false);
        let Some(x) = self.extras.as_mut() else {
            return;
        };
        match x.starter.exited() {
            Ok(true) => self.extras_start(),
            Ok(false) => {}
            Err(queued) => {
                for (name, q) in queued {
                    self.extras_fail(
                        q,
                        format!("{name}: ermine-extras exited before it registered {name}"),
                    );
                }
            }
        }
    }

    /// The start failed: every queued invocation fails with `reason`.
    fn extras_fail_all(&mut self, reason: String) {
        let Some(x) = self.extras.as_mut() else {
            return;
        };
        let queued = x.starter.exited().err().unwrap_or_default();
        for (name, q) in queued {
            self.extras_fail(q, format!("{name}: cannot start ermine-extras: {reason}"));
        }
    }

    fn extras_fail(&mut self, (_, waiter): Queued, msg: String) {
        self.error(msg.clone());
        let Some(id) = waiter else {
            return;
        };
        // Failed before its `command.run` returned (the process did not start): that one
        // captured the message and must not wait.
        if let Some(i) = self.rpc_inflight.iter().position(|k| *k == (0, id)) {
            self.rpc_inflight.remove(i);
        } else {
            self.rpc_remote_answered(0, id, vec![("error".into(), msg)]);
        }
    }

    /// Connection `conn` registered `name`: forward what waits for it.
    pub(super) fn extras_registered(&mut self, conn: u64, name: &str) {
        let Some(x) = self.extras.as_mut() else {
            return;
        };
        if !x.manifest.has(name) {
            return;
        }
        for (inv, waiter) in x.starter.registered(name) {
            let sent = self.rpc_invoke_remote(&inv, &rpc::remote_tag(conn));
            if let Some(key) = sent {
                self.rpc_inflight.retain(|k| *k != key);
                if let Some(id) = waiter {
                    self.rpc_rekey((0, id), key);
                }
            } else if let Some(id) = waiter {
                // Not sent: `rpc_invoke_remote` said why, the `command.run` hears it too.
                let msg = format!("{}: the script that registered it is gone", inv.name);
                self.rpc_remote_answered(0, id, vec![("error".into(), msg)]);
            }
        }
    }

    /// An invocation sent to connection `conn` (request `id`) that it never answered, as
    /// it went: true when it was the script's and waits for the next process.
    pub(super) fn extras_requeue(&mut self, conn: u64, id: u64, inv: &Invocation) -> bool {
        if !self
            .extras
            .as_ref()
            .is_some_and(|x| x.manifest.has(&inv.name))
        {
            return false;
        }
        let waiter = self.rpc_has_waiter((conn, id)).then(|| {
            self.next_search_waiter += 1;
            self.rpc_rekey((conn, id), (0, self.next_search_waiter));
            self.next_search_waiter
        });
        tracing::info!(
            name = inv.name,
            "ermine-extras went before answering; again"
        );
        self.extras_queue(inv.clone(), waiter);
        true
    }

    pub(super) fn extras_deadline(&self) -> Option<Instant> {
        self.extras.as_ref().and_then(|x| x.starter.deadline())
    }

    pub(super) fn extras_tick(&mut self, now: Instant) {
        let Some(x) = self.extras.as_mut() else {
            return;
        };
        for (name, q) in x.starter.expired(now) {
            self.extras_fail(
                q,
                format!(
                    "{name}: ermine-extras did not start within {} s",
                    START_TIMEOUT.as_secs()
                ),
            );
        }
    }
}
