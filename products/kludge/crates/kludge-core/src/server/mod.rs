//! The kludge daemon: one process owning the shared state, serving N
//! thin terminal clients over a Unix socket.
//!
//! Shape:
//!
//! - [`serve`] binds the socket, builds [`Services`] once, then accepts
//!   connections forever.
//! - Each accepted connection is handshaked, then either starts a new
//!   session (its own thread, its own [`App`]) or re-attaches to an
//!   existing one.
//! - A session outlives its client. Closing a terminal detaches; the
//!   session keeps running and `kludge --attach <id>` picks it back up
//!   with tab state intact.
//!
//! Sessions are isolated from each other: each runs on its own thread
//! under `catch_unwind`, so one tab panicking takes down that client's
//! session rather than everybody else's.

mod accept_backoff;
#[cfg(test)]
mod debug_project_stop_tests;
#[cfg(test)]
mod debug_set_ended_tests;
pub mod session;
#[cfg(test)]
mod ws_list_tests;

use std::collections::HashMap;
use std::io;
use std::io::Write;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use kludge_ipc::{
    Attach, ClientMsg, ClientSettings, ModelStatus, PROTOCOL_VERSION, ServerMsg, ServerStatus,
    SessionId, SessionInfo, TermCaps,
};
use kludge_lsp::LspManager;

use crate::app::Services;
use crate::config_hub::{ConfigHub, Overrides};
use crate::paths;
use crate::runtime::Runtime;
use session::{SessionHandle, spawn_session};

/// Registry of live sessions, shared between the accept loop and the
/// session threads.
pub struct Registry {
    sessions: Mutex<HashMap<SessionId, Arc<SessionHandle>>>,
    next_id: AtomicU32,
}

impl Registry {
    fn new() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            next_id: AtomicU32::new(1),
        }
    }

    pub(crate) fn allocate_id(&self) -> SessionId {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    pub(crate) fn insert(&self, handle: Arc<SessionHandle>) {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner()).insert(handle.id, handle);
    }

    /// Called by a session thread as it exits.
    pub fn remove(&self, id: SessionId) {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
    }

    pub(crate) fn get(&self, id: SessionId) -> Option<Arc<SessionHandle>> {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner()).get(&id).cloned()
    }

    fn len(&self) -> usize {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Snapshot for `kludge --list` (and the session switcher).
    pub(crate) fn list(&self) -> Vec<SessionInfo> {
        let mut out: Vec<SessionInfo> = self
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .map(|h| h.info())
            .collect();
        out.sort_by_key(|s| s.id);
        out
    }

    /// Sessions with no client attached right now.
    fn detached(&self) -> Vec<Arc<SessionHandle>> {
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .filter(|h| !h.attached())
            .cloned()
            .collect()
    }

    /// Wait until none of `ids` is registered, or `timeout` elapses.
    /// Returns the ids that did leave.
    fn wait_gone(&self, ids: &[SessionId], timeout: std::time::Duration) -> Vec<SessionId> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let live: Vec<SessionId> = ids
                .iter()
                .copied()
                .filter(|id| self.get(*id).is_some())
                .collect();
            if live.is_empty() || std::time::Instant::now() >= deadline {
                return ids
                    .iter()
                    .copied()
                    .filter(|id| !live.contains(id))
                    .collect();
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}

/// How long `--end` waits for a session to checkpoint and leave.
const END_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Answer one control request (`Attach::Control`).
///
/// Ending waits for the session's loop to exit — it checkpoints, drops
/// its `App` (buffers close their LSP documents on drop; the LSP servers
/// themselves are shared per root and stay) and its `DapManager` — so
/// the reply means "gone from the registry", not merely "asked".
fn handle_control(msg: ClientMsg, services: &Services, registry: &Registry) -> ServerMsg {
    match msg {
        ClientMsg::EndSession { id } => {
            let Some(handle) = registry.get(id) else {
                return ServerMsg::Refused {
                    reason: format!("no session {id}"),
                };
            };
            handle.end();
            let ids = registry.wait_gone(&[id], END_TIMEOUT);
            eprintln!("kludge server: session {id} ended by request");
            ServerMsg::Ended { ids }
        }
        ClientMsg::EndDetached => {
            let handles = registry.detached();
            let ids: Vec<SessionId> = handles.iter().map(|h| h.id).collect();
            for h in &handles {
                h.end();
            }
            let ids = registry.wait_gone(&ids, END_TIMEOUT);
            eprintln!("kludge server: ended {} detached session(s)", ids.len());
            ServerMsg::Ended { ids }
        }
        ClientMsg::Status => ServerMsg::Status(server_status(services, registry)),
        ClientMsg::ConfigPut { doc, text } => match services.hub.put(&doc, &text) {
            Ok(warnings) => {
                eprintln!(
                    "kludge server: config `{doc}` saved by `kludge config import`; reloaded"
                );
                // The pane and every session follow the hub's generation
                // on their next tick; this line tells the people looking.
                services
                    .chat
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push_system(format!("config: `{doc}` imported from the CLI | reloaded"));
                ServerMsg::ConfigPutOk {
                    warnings: warnings.lines(),
                }
            }
            Err(reason) => ServerMsg::Refused {
                reason: format!("config `{doc}` not saved: {reason}"),
            },
        },
        ClientMsg::EnvPut {
            profile,
            section,
            text,
        } => {
            let store = kludge_storage::EnvStore::new(services.kv.clone());
            let Some(part) = kludge_storage::Section::parse(&section) else {
                return ServerMsg::Refused {
                    reason: format!("unknown profile part `{section}` (http or env)"),
                };
            };
            match crate::profile_cmd::import_text(&store, &profile, part, &text) {
                // Every session's HTTP / Settings tab and child env
                // follow the env store's generation on their next poll.
                Ok(c) => {
                    eprintln!(
                        "kludge server: profile `{profile}` [{section}] imported by `kludge profile import` (added {}, replaced {})",
                        c.added, c.replaced
                    );
                    ServerMsg::EnvPutOk {
                        added: c.added,
                        replaced: c.replaced,
                        unchanged: c.unchanged,
                    }
                }
                Err(e) => ServerMsg::Refused {
                    reason: e.to_string(),
                },
            }
        }
        ClientMsg::EnvEdit { profile, edit } => {
            let store = kludge_storage::EnvStore::new(services.kv.clone());
            match crate::profile_cmd::edit_wire(&store, &profile, &edit) {
                // Sessions follow the env store's generation, as for
                // `EnvPut`. Names only in the log, never a value.
                Ok(done) => {
                    eprintln!(
                        "kludge server: profile `{profile}` {} by `kludge profile`",
                        crate::profile_cmd::edited_line(&done)
                    );
                    ServerMsg::EnvEditOk(done)
                }
                Err(reason) => ServerMsg::Refused { reason },
            }
        }
        ClientMsg::HttpImport { path, link } => http_import(services, &path, link),
        ClientMsg::HttpCurlImport(req) => http_curl_import(services, &req),
        ClientMsg::HttpUrlImport(req) => http_url_import(services, &req),
        ClientMsg::HttpEntryDelete { collection, name } => {
            http_entry_delete(services, &collection, &name)
        }
        ClientMsg::HttpProviderSave { name, body } => http_provider_save(services, &name, &body),
        ClientMsg::HttpFlowsAdopt => http_flows_adopt(services),
        ClientMsg::BundleImport { text, mode, only } => bundle_import(services, &text, &mode, only),
        ClientMsg::DbOp(op) => match crate::db_cmd::perform(&*services.kv, &op) {
            Ok(lines) => {
                eprintln!("kludge server: `kludge db` {op:?}: {}", lines.join(" | "));
                ServerMsg::DbOpOk { lines }
            }
            Err(reason) => ServerMsg::Refused {
                reason: format!("db: {reason}"),
            },
        },
        ClientMsg::KgIndex { roots, reset } => kg_index(services, roots, reset),
        ClientMsg::NotesAdd { note } => notes_add(services, note),
        ClientMsg::DebugSetEnded { set, app, reason } => {
            debug_set_ended(&services.debug_sets, &set, &app, reason, SET_APPEARS)
        }
        ClientMsg::DebugSetRelaunch { set, open } => {
            debug_set_relaunch(&services.debug_sets, &set, &open, SET_APPEARS)
        }
        ClientMsg::DebugSetClose { set } => {
            debug_set_close(&services.debug_sets, registry, &set, SET_APPEARS)
        }
        ClientMsg::DebugSetJoin { set } => debug_set_holders(&services.debug_sets, registry, &set),
        ClientMsg::DebugProjectStop { profile, name, env } => debug_project_stop(
            &services.debug_sets,
            &kludge_tab_editor::debug_set::LaunchTarget { profile, name, env },
            LAUNCH_APPEARS,
            STOP_WAIT,
        ),
        _ => ServerMsg::Refused {
            reason:
                "expected a control request (EndSession / EndDetached / Status / ConfigPut / EnvPut / EnvEdit / BundleImport / DbOp / KgIndex / HttpImport / HttpCurlImport / HttpUrlImport / HttpEntryDelete / HttpProviderSave / HttpFlowsAdopt / NotesAdd / DebugSetEnded / DebugSetRelaunch / DebugSetClose / DebugSetJoin / DebugProjectStop)"
                    .into(),
        },
    }
}

/// How long `DebugProjectStop` waits for the launch to appear: the
/// launcher may ask right after `kludge debug --project` returned to it,
/// before the new session's Editor has started Issei.
const LAUNCH_APPEARS: std::time::Duration = std::time::Duration::from_secs(2);

/// How long `DebugProjectStop` waits for Issei's `down` (a SIGTERM per
/// app group, its grace, then SIGKILL).
const STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// How long the server's end waits for its launches' `down`, after the
/// sessions' own (bounded) wait.
const SHUTDOWN_LAUNCH_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// `ClientMsg::DebugProjectStop` (8.19.1): `kludge debug --project <slug>
/// [--env e] --stop`. Every live launch of `target` this server started -
/// a session's, one `<leader> d l` left on the board, one with no
/// debugger yet - gets its one SIGTERM; the reply waits for each one's
/// `down`. A session showing it sees `down` as after `<leader> d q`. The
/// log names the target and the count.
fn debug_project_stop(
    board: &kludge_tab_editor::DebugSetBoard,
    target: &kludge_tab_editor::debug_set::LaunchTarget,
    appear: std::time::Duration,
    wait: std::time::Duration,
) -> ServerMsg {
    match board.stop_launches(target, appear, wait) {
        Ok(n) => {
            eprintln!(
                "kludge server: debug {}: stopped {n} launch(es) - apps down",
                target.label()
            );
            ServerMsg::DebugProjectStopped {
                launches: u32::try_from(n).unwrap_or(u32::MAX),
            }
        }
        Err(reason) => ServerMsg::Refused { reason },
    }
}

/// `ClientMsg::DebugSetJoin` (8.15, E-1): the sessions holding set `set`,
/// split by whether a client is attached; no wait (a launcher asks about
/// a set it opened long ago) and nothing handed.
fn debug_set_holders(
    board: &kludge_tab_editor::DebugSetBoard,
    registry: &Registry,
    set: &str,
) -> ServerMsg {
    let (mut detached, mut attached) = (Vec::new(), Vec::new());
    for id in board.holders(set) {
        match registry.get(id) {
            Some(h) if h.attached() => attached.push(id),
            Some(_) => detached.push(id),
            None => {}
        }
    }
    ServerMsg::DebugSetHolders { detached, attached }
}

/// Wait up to `wait` for a session to publish set `set` (a launcher may
/// speak right after asking for it).
fn wait_for_set(board: &kludge_tab_editor::DebugSetBoard, set: &str, wait: std::time::Duration) {
    let deadline = std::time::Instant::now() + wait;
    while !board.holds(set) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// `ClientMsg::DebugSetRelaunch` (8.15): `kludge debug --set <s>
/// --relaunch --app ...` against a running server. The new specs are
/// handed to every session holding the set (their Editor attaches on its
/// next poll); none within `wait`, an app the set lacks or an unreadable
/// `open` is a refusal. The log names the set and the apps.
fn debug_set_relaunch(
    board: &kludge_tab_editor::DebugSetBoard,
    set: &str,
    open: &str,
    wait: std::time::Duration,
) -> ServerMsg {
    let open: kludge_tab_editor::debug_set::DebugSetOpen = match serde_json::from_str(open) {
        Ok(o) => o,
        Err(e) => {
            return ServerMsg::Refused {
                reason: format!("debug set `{set}`: unreadable relaunch: {e}"),
            };
        }
    };
    if open.apps.is_empty() {
        return ServerMsg::Refused {
            reason: format!("debug set `{set}`: --relaunch needs at least one --app"),
        };
    }
    wait_for_set(board, set, wait);
    match board.relaunch(set, &open.apps) {
        Ok(sessions) => {
            let apps: Vec<&str> = open.apps.iter().map(|a| a.app.as_str()).collect();
            eprintln!(
                "kludge server: debug set `{set}`: relaunched {} - told session(s) {sessions:?}",
                apps.join(", ")
            );
            ServerMsg::DebugSetRelaunched { sessions }
        }
        Err(reason) => ServerMsg::Refused { reason },
    }
}

/// How long `--close` lets the sessions take the word (and disconnect
/// their debuggers) before it ends them anyway.
const CLOSE_TAKEN: std::time::Duration = std::time::Duration::from_secs(1);

/// `ClientMsg::DebugSetClose` (8.15): `kludge debug --set <s> --close`.
/// Every session holding the set first lets its debuggers go (the word on
/// the board, taken on its next poll; at most [`CLOSE_TAKEN`]), then ends
/// as `--end` ends one: its attached client gets `Quit` and exits, the
/// session's `App` drops (a debugger still connected disconnects on the
/// drop). The reply lists the sessions gone.
fn debug_set_close(
    board: &kludge_tab_editor::DebugSetBoard,
    registry: &Registry,
    set: &str,
    wait: std::time::Duration,
) -> ServerMsg {
    wait_for_set(board, set, wait);
    let sessions = match board.close(set) {
        Ok(s) => s,
        Err(reason) => return ServerMsg::Refused { reason },
    };
    let deadline = std::time::Instant::now() + CLOSE_TAKEN;
    while board.untaken(&sessions) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let handles: Vec<_> = sessions.iter().filter_map(|id| registry.get(*id)).collect();
    for h in &handles {
        h.end();
    }
    let ids: Vec<SessionId> = handles.iter().map(|h| h.id).collect();
    let ids = registry.wait_gone(&ids, END_TIMEOUT);
    eprintln!("kludge server: debug set `{set}`: closed - ended session(s) {ids:?}");
    ServerMsg::DebugSetClosed { sessions: ids }
}

/// How long `DebugSetEnded` waits for a session to show the set before it
/// refuses: a launcher may say an app ended a moment after it asked for
/// the set, before the new session's Editor has published it.
const SET_APPEARS: std::time::Duration = std::time::Duration::from_secs(2);

/// `ClientMsg::DebugSetEnded` (8.15): `kludge debug --set <s> --ended
/// <app>` against a running server. Handed to every session with the set
/// open (their Editor takes it on its next poll). No session holding the
/// set within `wait` is a refusal. The log names the set, the app and the
/// reason's length, never the reason.
fn debug_set_ended(
    board: &kludge_tab_editor::DebugSetBoard,
    set: &str,
    app: &str,
    reason: Option<String>,
    wait: std::time::Duration,
) -> ServerMsg {
    wait_for_set(board, set, wait);
    let note = kludge_tab_editor::debug_set::EndedNote {
        app: app.to_lowercase(),
        reason,
    };
    match board.deliver(set, &note) {
        Ok(sessions) => {
            eprintln!(
                "kludge server: debug set `{set}`: `{}` ended (reason: {} bytes) - told session(s) {sessions:?}",
                note.app,
                note.reason.as_deref().map_or(0, str::len)
            );
            ServerMsg::DebugSetEnded { sessions }
        }
        Err(reason) => ServerMsg::Refused { reason },
    }
}

/// `ClientMsg::KgIndex`: `kludge kg index` on the server's shared index
/// (its runtime's embedder, so a resident model is used), on this
/// control connection's thread - never a session's or the chat lock.
/// One line for the people looking when it is done.
fn kg_index(services: &Services, roots: Vec<std::path::PathBuf>, reset: bool) -> ServerMsg {
    // Each root through the server's index queue: one run at a time
    // with the sessions' (this control connection's thread waits).
    let queued = |root: &std::path::Path| {
        services.index_queue.run_blocking(crate::index_queue::Request::new(
            root.to_path_buf(),
            crate::index_queue::Source::Cli,
        ))
    };
    match crate::kg_cmd::run_index_with(&services.index, &roots, reset, &queued) {
        Ok(runs) => {
            // The repo hub notes follow the run (this connection's
            // thread, never a session's or the chat lock).
            (services.index_upgrade.hook())(&services.index);
            let ok = runs.iter().filter(|(_, r)| r.is_ok()).count();
            let line = format!(
                "kg: indexed {ok} of {} root(s) from the CLI{}",
                runs.len(),
                if reset { " (index reset first)" } else { "" }
            );
            eprintln!("kludge server: {line}");
            services
                .chat
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push_system(line);
            ServerMsg::KgIndexed(runs)
        }
        Err(reason) => ServerMsg::Refused {
            reason: format!("kg index: {reason}"),
        },
    }
}

/// `ClientMsg::NotesAdd`: `kludge notes add` with the server's store and
/// resident model, on this control connection's thread. Every session's
/// Notes tab reads the new note on its next reload; the editor's
/// `<leader> t n` sees its code links at once (`notes/code_links`).
#[cfg(feature = "tab-notes")]
fn notes_add(services: &Services, note: kludge_ipc::NoteDraft) -> ServerMsg {
    match crate::notes_cmd::add_with(
        services.kv.clone(),
        services.vec.clone(),
        services.embed.clone(),
        services.rt.clone(),
        &services.config().notes,
        note,
    ) {
        Ok(id) => {
            eprintln!("kludge server: note {id} added by `kludge notes add`");
            // A decision lands in its repo hub's `## Decisions`.
            services.after_index();
            ServerMsg::NoteAdded { id }
        }
        Err(reason) => ServerMsg::Refused {
            reason: format!("notes add: {reason}"),
        },
    }
}

#[cfg(not(feature = "tab-notes"))]
fn notes_add(_: &Services, _: kludge_ipc::NoteDraft) -> ServerMsg {
    ServerMsg::Refused {
        reason: "this kludge was built without the Notes tab (feature tab-notes)".into(),
    }
}

/// `ClientMsg::BundleImport`: the CLI's import, then one reload when a
/// document changed, so every session follows. Profiles and collections
/// are followed through their store generations.
fn bundle_import(services: &Services, text: &str, mode: &str, only: Option<String>) -> ServerMsg {
    let opts = match crate::bundle::ImportOpts::from_wire(mode, only.as_deref()) {
        Ok(o) => o,
        Err(reason) => return ServerMsg::Refused { reason },
    };
    match crate::bundle::import(&services.kv, text, &opts) {
        Ok(out) => {
            if out.docs_changed {
                services.hub.reload();
            }
            let last = out.lines.last().cloned().unwrap_or_default();
            eprintln!("kludge server: `kludge config bundle import`: {last}");
            services
                .chat
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push_system(format!(
                    "config: bundle imported from the CLI | {last}{}",
                    if out.docs_changed { " | reloaded" } else { "" }
                ));
            ServerMsg::BundleImportOk { lines: out.lines }
        }
        Err(reason) => ServerMsg::Refused { reason },
    }
}

/// `ClientMsg::HttpImport`: the same store step as the CLI's direct path.
/// Every session's HTTP tab follows the collections generation (and the
/// env store's, for imported environments) on its next poll.
#[cfg(feature = "tab-http")]
fn http_import(services: &Services, path: &std::path::Path, link: bool) -> ServerMsg {
    match kludge_tab_http::import::import_into_store(&services.kv, path, link) {
        Ok(rep) => {
            eprintln!(
                "kludge server: {} (`kludge http import {}`)",
                rep.summary(),
                path.display()
            );
            ServerMsg::HttpImportOk {
                summary: rep.summary(),
                lines: rep.lines,
            }
        }
        Err(reason) => ServerMsg::Refused {
            reason: format!("not imported: {reason}"),
        },
    }
}

#[cfg(not(feature = "tab-http"))]
fn http_import(_: &Services, _: &std::path::Path, _: bool) -> ServerMsg {
    ServerMsg::Refused {
        reason: "this kludge was built without the HTTP tab (feature tab-http)".into(),
    }
}

/// `ClientMsg::HttpUrlImport`: `kludge http import <url>` against a running
/// server - the definition the CLI fetched, stored here
/// (`import::import_spec`, the CLI's direct path too), saved before the
/// reply. The log names the collection and the URLs, never the text.
#[cfg(feature = "tab-http")]
fn http_url_import(services: &Services, req: &kludge_ipc::UrlImport) -> ServerMsg {
    match kludge_tab_http::import::import_spec(
        &services.kv,
        &req.text,
        &req.definition,
        &req.source,
    ) {
        Ok(r) => {
            eprintln!(
                "kludge server: {} (`kludge http import {}`)",
                r.summary(),
                req.source
            );
            ServerMsg::HttpUrlImported(spec_wire(r))
        }
        Err(reason) => ServerMsg::Refused {
            reason: format!("not imported: {reason}"),
        },
    }
}

/// [`kludge_tab_http::import::SpecReport`] as the wire carries it.
#[cfg(feature = "tab-http")]
pub(crate) fn spec_wire(r: kludge_tab_http::import::SpecReport) -> kludge_ipc::UrlImported {
    kludge_ipc::UrlImported {
        collection: r.collection,
        source: r.source,
        definition: r.definition,
        created: r.created,
        requests: r.requests,
        added: r.added,
        updated: r.updated,
        removed: r.removed,
        kept: r.kept,
        paths: r.paths,
    }
}

#[cfg(not(feature = "tab-http"))]
fn http_url_import(_: &Services, _: &kludge_ipc::UrlImport) -> ServerMsg {
    ServerMsg::Refused {
        reason: "this kludge was built without the HTTP tab (feature tab-http)".into(),
    }
}

/// `ClientMsg::HttpCurlImport`: `kludge http import --curl` against a
/// running server, the same store step as the CLI's direct path
/// (`import_curl`), saved before the reply. The log names the request's
/// path only - never the command, which may hold a credential.
#[cfg(feature = "tab-http")]
fn http_curl_import(services: &Services, req: &kludge_ipc::CurlImport) -> ServerMsg {
    use kludge_tab_http::import::{CurlDone, import_curl_matched};
    let opts = kludge_tab_http::import::CurlImportOpts {
        collection: req.collection.clone(),
        folder: req.folder.clone(),
        name: req.name.clone(),
        replace: req.replace,
        entry: req.entry.clone(),
        // 8.1: the match resolves URLs over this profile's vars.
        profile: Some(req.profile.clone().unwrap_or_else(|| {
            services
                .hub
                .config()
                .profiles
                .starting_profile()
                .to_string()
        })),
    };
    match import_curl_matched(&services.kv, &req.text, &opts, false) {
        Ok(CurlDone::Entry(e)) => {
            eprintln!(
                "kludge server: {} entry `{}` of {} (`kludge http import --curl`, matches {})",
                if e.updated { "replaced" } else { "added" },
                e.entry.as_deref().unwrap_or(""),
                e.collection,
                e.matched
            );
            ServerMsg::HttpCurlImported(curl_entry_wire(e))
        }
        Ok(CurlDone::Request(done)) => {
            eprintln!(
                "kludge server: {} `{}` (`kludge http import --curl`)",
                if done.replaced {
                    "replaced"
                } else {
                    "imported"
                },
                done.path
            );
            ServerMsg::HttpCurlImported(curl_request_wire(done))
        }
        Ok(CurlDone::WouldAddRequest { .. }) => ServerMsg::Refused {
            // Never: the server is never asked for a dry run.
            reason: "a dry run reached the server".into(),
        },
        Err(e) => ServerMsg::Refused {
            reason: e.message().to_string(),
        },
    }
}

/// A saved curl request as the wire carries it (`kind` `request`).
#[cfg(feature = "tab-http")]
pub(crate) fn curl_request_wire(
    done: kludge_tab_http::import::CurlImported,
) -> kludge_ipc::CurlImported {
    kludge_ipc::CurlImported {
        collection: done.collection,
        folder: done.folder,
        name: done.name,
        path: done.path,
        created_collection: done.created_collection,
        replaced: done.replaced,
        kind: "request".into(),
        matched: None,
        entry: None,
        vars: Vec::new(),
        headers: Vec::new(),
        dropped: done.dropped,
        body: false,
        updated: false,
    }
}

/// A curl import's entry as the wire carries it (`kind` `entry`: `name`
/// the entry's, `path` the matched request's).
#[cfg(feature = "tab-http")]
pub(crate) fn curl_entry_wire(
    e: kludge_tab_http::import::EntryImported,
) -> kludge_ipc::CurlImported {
    kludge_ipc::CurlImported {
        collection: e.collection,
        folder: None,
        name: e.entry.clone().unwrap_or_default(),
        path: e.matched.clone(),
        created_collection: false,
        replaced: e.updated,
        kind: "entry".into(),
        matched: Some(e.matched),
        entry: e.entry,
        vars: e.vars,
        headers: e.headers,
        dropped: e.dropped,
        body: e.body,
        updated: e.updated,
    }
}

/// `ClientMsg::HttpEntryDelete`: `kludge http entries delete` against a
/// running server; every session's entries picker re-reads on its next
/// poll (`entries_generation`). The log names the entry only.
#[cfg(feature = "tab-http")]
fn http_entry_delete(services: &Services, collection: &str, name: &str) -> ServerMsg {
    match kludge_tab_http::entries::delete(&*services.kv, collection, name) {
        Ok(e) => {
            eprintln!(
                "kludge server: deleted entry `{}` of {} (`kludge http entries delete`)",
                e.name, e.collection
            );
            ServerMsg::HttpEntryDeleted {
                collection: e.collection,
                entry: e.name,
            }
        }
        Err(reason) => ServerMsg::Refused { reason },
    }
}

/// `ClientMsg::HttpProviderSave`: `kludge http providers save` against a
/// running server (the CLI checked the name); every session's HTTP tab
/// re-reads its entries on its next poll (`providers_generation`). The
/// log names the provider and the size, never the body.
#[cfg(feature = "tab-http")]
fn http_provider_save(services: &Services, name: &str, body: &str) -> ServerMsg {
    if name.trim().is_empty() || body.trim().is_empty() {
        return ServerMsg::Refused {
            reason: "a provider save needs a name and a body".into(),
        };
    }
    match kludge_tab_http::store_provider_entry(&*services.kv, name, body) {
        Ok(done) => {
            eprintln!(
                "kludge server: provider `{}` entry {} ({} bytes, `kludge http providers save`)",
                done.name,
                if done.replaced { "replaced" } else { "saved" },
                done.bytes
            );
            ServerMsg::HttpProviderSaved {
                name: done.name,
                replaced: done.replaced,
                bytes: done.bytes as u64,
            }
        }
        Err(reason) => ServerMsg::Refused { reason },
    }
}

#[cfg(not(feature = "tab-http"))]
fn http_provider_save(_: &Services, _: &str, _: &str) -> ServerMsg {
    ServerMsg::Refused {
        reason: "this kludge was built without the HTTP tab (feature tab-http)".into(),
    }
}

/// `ClientMsg::HttpFlowsAdopt`: `kludge http flows adopt` against a
/// running server - the store backup (`http_cmd::flows_backup`, the
/// server's handed key), then the moves; every session's HTTP tab
/// re-reads its collections and flows on its next poll. The log counts.
#[cfg(feature = "tab-http")]
fn http_flows_adopt(services: &Services) -> ServerMsg {
    http_flows_adopt_with(services, crate::http_cmd::flows_backup)
}

/// [`http_flows_adopt`] with the backup given (the tests' own store).
#[cfg(feature = "tab-http")]
fn http_flows_adopt_with(services: &Services, backup: kludge_tab_http::flows::Backup) -> ServerMsg {
    let tag = kludge_tab_http::flows::backup_tag();
    match kludge_tab_http::flows::adopt(&services.kv, false, &|| backup(&tag)) {
        Ok(r) => {
            eprintln!("kludge server: {} (`kludge http flows adopt`)", r.line());
            let row = |a: kludge_tab_http::flows::Adopted| kludge_ipc::AdoptedFlow {
                request: a.request,
                collection: a.collection,
                flow: a.flow,
                flowid: a.flowid,
                target: a.target,
                why: a.why,
            };
            ServerMsg::HttpFlowsAdopted(kludge_ipc::FlowsAdopted {
                backup: r.backup,
                moved: r.moved.into_iter().map(row).collect(),
                skipped: r.skipped.into_iter().map(row).collect(),
            })
        }
        Err(reason) => ServerMsg::Refused { reason },
    }
}

#[cfg(not(feature = "tab-http"))]
fn http_flows_adopt(_: &Services) -> ServerMsg {
    ServerMsg::Refused {
        reason: "this kludge was built without the HTTP tab (feature tab-http)".into(),
    }
}

#[cfg(not(feature = "tab-http"))]
fn http_entry_delete(_: &Services, _: &str, _: &str) -> ServerMsg {
    ServerMsg::Refused {
        reason: "this kludge was built without the HTTP tab (feature tab-http)".into(),
    }
}

#[cfg(not(feature = "tab-http"))]
fn http_curl_import(_: &Services, _: &kludge_ipc::CurlImport) -> ServerMsg {
    ServerMsg::Refused {
        reason: "this kludge was built without the HTTP tab (feature tab-http)".into(),
    }
}

/// Snapshot for `kludge server status`.
fn server_status(services: &Services, registry: &Registry) -> ServerStatus {
    let embed = &services.embed;
    let now = std::time::Instant::now();
    let reports = crate::reembed::table_reports(
        services.kv.as_ref(),
        services.vec.as_ref(),
        &embed.identity(),
        Some(&services.reembed),
    );
    let index = index_line(services, now);
    let llm = kludge_agents::local::status_line();
    let docs = services.help.docs_status();
    let parts = StatusParts {
        reports: &reports,
        index: &index,
        llm: &llm,
        docs: docs.as_deref(),
        now,
    };
    let json = status_json(services, registry, &parts);
    ServerStatus {
        sessions: registry.list(),
        // `backend` is the identity (`bundled bge-small-en-v1.5
        // (384-dim)`), `state` its state word then one line per vector
        // table (the client prints them under the embeddings line).
        model: ModelStatus {
            backend: embed.identity().label(),
            state: embeddings_state(services, &reports),
            // Never loaded means never used: report no age at all.
            last_used_secs: embed_last_used(services),
        },
        threads: process_thread_count(),
        store: store_desc(services),
        index: status_tail(
            &index_status(services, now, &index),
            &help_status(&llm, docs.as_deref()),
        ),
        json: json.to_string(),
    }
}

/// What both halves of the status (the lines and the JSON) are built
/// from, read once.
struct StatusParts<'a> {
    reports: &'a [crate::reembed::TableReport],
    index: &'a str,
    llm: &'a str,
    docs: Option<&'a str>,
    now: std::time::Instant,
}

fn embed_last_used(services: &Services) -> Option<u64> {
    let embed = &services.embed;
    embed
        .last_used_age()
        .filter(|_| embed.load_count() > 0)
        .map(|d| d.as_secs())
}

fn store_desc(services: &Services) -> String {
    services
        .store_desc
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|d| d())
        .unwrap_or_default()
}

/// `kludge server status --json` (without `server`, the client's part):
/// `{sessions: {attached, detached, list}, embeddings: {backend, model,
/// dim, state, last_used_secs}, tables: [TableReport::json], reembed:
/// {running, table, model, done, total, state} | null, index: {state,
/// roots, detail, progress}, llm: {state, model, bytes, compute, error,
/// line}, help_docs, store: {path, bytes}, threads}` - the same facts as
/// the text lines, one for one.
fn status_json(
    services: &Services,
    registry: &Registry,
    parts: &StatusParts<'_>,
) -> serde_json::Value {
    use serde_json::{Value, json};
    let sessions = registry.list();
    let attached = sessions.iter().filter(|s| s.attached).count();
    let list: Vec<Value> = sessions
        .iter()
        .map(|s| {
            json!({
                "id": s.id, "cwd": s.cwd, "active_tab": s.active_tab,
                "attached": s.attached, "age_secs": s.age_secs,
                "buffers": s.buffers, "built_tabs": s.built_tabs,
            })
        })
        .collect();
    let active = services.embed.identity();
    let progress = services.index.reembed_progress();
    let mut reembed = services.reembed.json();
    let converting = reembed.get("state").and_then(Value::as_str) == Some("running");
    if !converting && let Some(p) = &progress {
        let running = services.index_upgrade.is_running();
        reembed = json!({
            "running": running,
            "table": kludge_storage::CODER_CHUNKS_TABLE,
            "model": p.model,
            "done": p.chunks_done,
            "total": p.chunks_total,
            "state": if running { "running" } else { "queued" },
        });
    }
    let roots = services.index.indexed_roots().len();
    let (state, index_progress) = match &progress {
        Some(p) => (
            "reembedding",
            json!({
                "repos_done": p.repos_done, "repos_total": p.repos_total,
                "chunks_done": p.chunks_done, "chunks_total": p.chunks_total,
            }),
        ),
        None => match services.index_upgrade.phase_word(parts.now) {
            Some(w) => (
                w,
                services
                    .index_upgrade
                    .batch_progress()
                    .map(|(d, t)| {
                        json!({
                            "repos_done": d, "repos_total": t,
                            "chunks_done": null, "chunks_total": null,
                        })
                    })
                    .unwrap_or(Value::Null),
            ),
            None if parts.index.is_empty() => ("none", Value::Null),
            None if parts.index.starts_with(crate::chat::STALE_INDEX_PREFIX) => {
                ("stale", Value::Null)
            }
            None => ("up_to_date", Value::Null),
        },
    };
    let store = store_desc(services);
    let (path, bytes) = match store
        .strip_suffix(" bytes)")
        .and_then(|s| s.rsplit_once(" ("))
    {
        Some((p, b)) => (Some(p.to_string()), b.parse::<u64>().ok()),
        None => ((!store.is_empty()).then(|| store.clone()), None),
    };
    let threads = process_thread_count();
    json!({
        "sessions": {"attached": attached, "detached": sessions.len() - attached, "list": list},
        "embeddings": {
            "backend": active.backend,
            "model": active.model,
            "dim": active.dim,
            "state": services.embed.state_text(),
            "last_used_secs": embed_last_used(services),
        },
        "tables": parts.reports.iter().map(crate::reembed::TableReport::json).collect::<Vec<_>>(),
        "reembed": reembed,
        "index": {
            "state": state,
            "roots": roots,
            "detail": parts.index,
            "progress": index_progress,
        },
        "llm": llm_json(parts.llm),
        "help_docs": parts.docs,
        "store": {"path": path, "bytes": bytes},
        "threads": (threads > 0).then_some(threads),
    })
}

/// The in-process LLM for `--json`: `{state, model, bytes, compute,
/// error, line}` (`state` `not_loaded` / `loading` / `resident` /
/// `failed` / `absent` - not in this build).
fn llm_json(line: &str) -> serde_json::Value {
    use kludge_agents::local::LlmState;
    let state = if line == "llm: not in this build" {
        None
    } else {
        Some(kludge_agents::local::global_llm().map_or(LlmState::NotLoaded, |l| l.state()))
    };
    let (word, model, bytes, compute, error) = match state {
        None => ("absent", None, None, None, None),
        Some(LlmState::NotLoaded) => ("not_loaded", None, None, None, None),
        Some(LlmState::Loading) => ("loading", None, None, None, None),
        Some(LlmState::Resident { model, bytes, path }) => {
            ("resident", Some(model), Some(bytes), Some(path), None)
        }
        Some(LlmState::Failed(why)) => ("failed", None, None, None, Some(why)),
    };
    serde_json::json!({
        "state": word, "model": model, "bytes": bytes, "compute": compute,
        "error": error, "line": line,
    })
}

/// `kludge server status`'s embeddings state: `resident` / `unloaded` /
/// `failed: <why>` / `disabled: <why>` / `remote`, then a line per vector
/// table - `notes/items  3 rows  768-dim  nomic-embed-text  MISMATCH -
/// queued` / `... re-embedding 2/3` / `... ok` (store reads; a control
/// thread, never a session's).
fn embeddings_state(services: &Services, reports: &[crate::reembed::TableReport]) -> String {
    let mut lines = vec![services.embed.state_text()];
    lines.extend(reports.iter().map(crate::reembed::TableReport::line));
    lines.join("\n")
}

/// The LLM's line, then (with `[[chat.help_docs]]`) the help docs' (`help
/// docs: plyterm 4 files, ermine 3 files (1 missing)` / `help docs: not
/// read yet`): counts from the slot's last read, no I/O here.
fn help_status(llm: &str, docs: Option<&str>) -> String {
    match docs {
        Some(d) => status_tail(llm, d),
        None => llm.to_string(),
    }
}

/// `ServerStatus::index` carries the index line, then the in-process
/// LLM's (`llm: qwen3-4b resident (metal), 2.4 GB` / `llm: not loaded`),
/// one per `\n`: the wire type is unchanged (protocol 17), and the client
/// prints every line.
fn status_tail(index: &str, llm: &str) -> String {
    match (index.is_empty(), llm.is_empty()) {
        (true, _) => llm.to_string(),
        (_, true) => index.to_string(),
        _ => format!("{index}\n{llm}"),
    }
}

/// `kludge server status`'s index lines: the re-embed's notice, then
/// the index's own line ([`index_line`]).
fn index_status(services: &Services, now: std::time::Instant, index: &str) -> String {
    match services.reembed.notice(now) {
        Some(r) => status_tail(&r, index),
        None => index.to_string(),
    }
}

/// The index's own line: a re-embed in progress from the store
/// (`Index::reembed_progress`: `index: re-embedding (1/1 repos, 75/302
/// chunks)`, the numbers `kludge kg search` shows), else the status
/// row's notice, else whether every root is current (store reads: this
/// runs on a control connection's thread, never a session's).
fn index_line(services: &Services, now: std::time::Instant) -> String {
    if let Some(p) = services.index.reembed_progress() {
        let line = p.line();
        return match services.index_upgrade.notice(now) {
            Some(n) if n.starts_with("index: upgrade waiting") => format!("{line}\n{n}"),
            _ => line,
        };
    }
    if let Some(n) = services.index_upgrade.notice(now) {
        return n;
    }
    let roots = services.index.indexed_roots().len();
    if roots == 0 {
        return String::new();
    }
    match services.index.stale_roots().len() {
        0 => format!(
            "index: up to date ({roots} root{})",
            if roots == 1 { "" } else { "s" }
        ),
        n => crate::chat::stale_index_line(n),
    }
}

/// Threads in this process, or 0 when the platform won't say.
pub fn process_thread_count() -> u32 {
    #[cfg(target_os = "macos")]
    {
        let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
        // SAFETY: `info` is a correctly sized, writable `proc_taskinfo`.
        let n = unsafe {
            libc::proc_pidinfo(
                std::process::id() as libc::c_int,
                libc::PROC_PIDTASKINFO,
                0,
                (&mut info as *mut libc::proc_taskinfo).cast(),
                size,
            )
        };
        if n == size {
            return info.pti_threadnum.max(0) as u32;
        }
        0
    }
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find_map(|l| l.strip_prefix("Threads:"))
                    .and_then(|v| v.trim().parse().ok())
            })
            .unwrap_or(0)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        0
    }
}

/// Names of this process's threads (empty string for an unnamed one),
/// or an empty list when the platform won't say. Test hook for the
/// thread audit; `kludge server status` only reports the count.
#[cfg(test)]
pub fn process_thread_names() -> Vec<String> {
    #[cfg(target_os = "macos")]
    {
        // <sys/proc_info.h>: PROC_PIDLISTTHREADS lists thread handles,
        // PROC_PIDTHREADINFO reads one (including `pth_name`).
        const PROC_PIDLISTTHREADS: libc::c_int = 6;
        let pid = std::process::id() as libc::c_int;
        let mut ids = vec![0u64; 512];
        let bytes = (ids.len() * std::mem::size_of::<u64>()) as libc::c_int;
        // SAFETY: `ids` is a writable buffer of `bytes` bytes.
        let n = unsafe {
            libc::proc_pidinfo(pid, PROC_PIDLISTTHREADS, 0, ids.as_mut_ptr().cast(), bytes)
        };
        if n <= 0 {
            return Vec::new();
        }
        ids.truncate(n as usize / std::mem::size_of::<u64>());
        ids.iter()
            .filter_map(|&id| {
                let mut info: libc::proc_threadinfo = unsafe { std::mem::zeroed() };
                let size = std::mem::size_of::<libc::proc_threadinfo>() as libc::c_int;
                // SAFETY: `info` is a correctly sized, writable `proc_threadinfo`.
                let got = unsafe {
                    libc::proc_pidinfo(
                        pid,
                        libc::PROC_PIDTHREADINFO,
                        id,
                        (&mut info as *mut libc::proc_threadinfo).cast(),
                        size,
                    )
                };
                (got == size).then(|| {
                    let raw: Vec<u8> = info
                        .pth_name
                        .iter()
                        .take_while(|c| **c != 0)
                        .map(|c| *c as u8)
                        .collect();
                    String::from_utf8_lossy(&raw).into_owned()
                })
            })
            .collect()
    }
    #[cfg(target_os = "linux")]
    {
        std::fs::read_dir("/proc/self/task")
            .map(|d| {
                d.filter_map(Result::ok)
                    .map(|e| {
                        std::fs::read_to_string(e.path().join("comm"))
                            .unwrap_or_default()
                            .trim()
                            .to_string()
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        Vec::new()
    }
}

/// Set by the SIGTERM handler. Only ever written from a signal
/// context, so it is a bare atomic — nothing else is async-signal-safe.
static SHUTDOWN_REQUESTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn on_terminate(_sig: libc::c_int) {
    SHUTDOWN_REQUESTED.store(true, Ordering::Relaxed);
}

/// Install a SIGTERM/SIGINT handler that asks for a graceful stop.
///
/// Deliberately *without* `SA_RESTART`: the accept loop is parked in
/// `accept()`, and we want that call to fail with `EINTR` so the loop
/// gets a chance to notice the flag. With restart semantics the server
/// would sit there until the next client connected.
#[cfg(unix)]
fn install_shutdown_handler() {
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = on_terminate as *const () as usize;
        action.sa_flags = 0;
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut());
        libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut());
    }
}

#[cfg(not(unix))]
fn install_shutdown_handler() {}

/// Wake the accept loop once a shutdown has been requested.
///
/// The handler sets a flag, but the loop is parked in `accept()`, and
/// std's `UnixListener::accept` retries `EINTR` internally — so the
/// signal alone never returns control to us and the flag would only be
/// noticed when the next client happened to connect. A signal handler
/// can't connect to a socket itself (not async-signal-safe), so this
/// thread watches the flag and makes the one wake-up connection on its
/// behalf. That's the same nudge `kludge server stop` gives via its
/// liveness probe, made deliberate.
fn spawn_shutdown_waker(sock_path: std::path::PathBuf) {
    std::thread::Builder::new()
        .name("kludge-shutdown-waker".into())
        .spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_millis(100));
                if SHUTDOWN_REQUESTED.load(Ordering::Relaxed) {
                    let _ = UnixStream::connect(&sock_path);
                    return;
                }
            }
        })
        .ok();
}

/// Metadata written next to the socket so a client can tell a live
/// server from a stale socket left by a crash.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ServerMeta {
    pub pid: u32,
    pub version: String,
    pub protocol: u32,
}

/// Build the shared layers the way the server (and standalone) starts:
/// the store (`kludge_storage::open`; refused first when the home holds
/// only a store this build cannot read - `legacy_store`), the runtime,
/// then the config store — the one-time legacy import, defaults, and
/// every document parsed from it — then `Services`. Nothing here reads a
/// config file unless an override (`$KLUDGE_CONFIG_PATH` & co.) names
/// one.
pub fn startup_services() -> color_eyre::Result<Arc<Services>> {
    crate::legacy_store::refuse_legacy_store()?;
    kludge_tab_git::enable_draft_log();
    let opened =
        kludge_storage::open().map_err(|e| color_eyre::eyre::eyre!("open the store: {e}"))?;
    startup_services_on(opened)
}

/// [`startup_services`] over an already opened store.
pub fn startup_services_on(
    opened: kludge_storage::OpenedStore,
) -> color_eyre::Result<Arc<Services>> {
    let runtime = Runtime::spawn();
    let rt = runtime.handle().clone();
    let kv = opened.kv.clone();
    let vec = opened.vec.clone();
    let hub = ConfigHub::open(
        kv.clone(),
        paths::store_data_dir().as_deref(),
        Overrides::from_env(),
    );
    // (Here, not in `Services::new`, so the log lines print before any
    // TUI owns the terminal.)
    for line in prepare_rows(&kv, std::time::SystemTime::now()) {
        eprintln!("kludge: {line}");
    }
    let lsp = Arc::new(LspManager::new(rt.clone()));
    let services = Services::new(lsp, kv, vec, rt, hub)?;
    let desc: Box<dyn Fn() -> String + Send + Sync> = Box::new(move || opened.describe());
    *services
        .store_desc
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(desc);
    Ok(Arc::new(services))
}

/// Start-time housekeeping of the store's rows; the log lines. Profiles:
/// seed the five defaults on the first start and move the HTTP tab's old
/// `http/envs` rows over, once (a warm start is two small reads). The
/// Cloud tab's stored temporary credentials and the HTTP tab's OAuth
/// tokens: drop the expired (a token with a refresh token keeps only
/// that).
fn prepare_rows(kv: &kludge_storage::KvHandle, now: std::time::SystemTime) -> Vec<String> {
    let env = kludge_storage::EnvStore::new(kv.clone()).prepare();
    #[cfg(feature = "tab-cloud")]
    let cloud = kludge_tab_cloud::auth::store::prepare(kv, now);
    #[cfg(not(feature = "tab-cloud"))]
    let cloud: Vec<String> = Vec::new();
    #[cfg(feature = "tab-http")]
    let http = {
        let secs = now
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        kludge_tab_http::prune_expired(&**kv, secs).log_line()
    };
    #[cfg(not(feature = "tab-http"))]
    let http: Option<String> = {
        let _ = now;
        None
    };
    env.into_iter().chain(cloud).chain(http).collect()
}

/// What the client needs from the config before it touches its tty.
fn client_settings(services: &Services) -> ClientSettings {
    ClientSettings {
        image_protocol: services.config().explorer.image_protocol.clone(),
    }
}

/// Read the `Caps` an attaching client sends after `Welcome`. `None`
/// (after refusing) when it sent anything else.
fn read_caps(reader: &mut UnixStream, writer: &mut UnixStream) -> io::Result<Option<TermCaps>> {
    match kludge_ipc::read_msg::<_, ClientMsg>(reader)? {
        ClientMsg::Caps(term) => Ok(Some(term)),
        _ => {
            refuse(writer, "expected Caps after Welcome")?;
            Ok(None)
        }
    }
}

/// Run the daemon. Blocks until the last session exits.
pub fn serve() -> color_eyre::Result<()> {
    // Asked before anything below makes the new folder (its `run/`, the
    // store); logged with the other start lines.
    let unmigrated = crate::legacy_store::unmigrated_line();
    let sock_path = paths::socket_path()?;

    // A socket file left behind by a crashed server would make `bind`
    // fail with EADDRINUSE forever. Probe it: if something answers, a
    // server really is running and we should not start a second one.
    if sock_path.exists() {
        if UnixStream::connect(&sock_path).is_ok() {
            return Err(color_eyre::eyre::eyre!(
                "a kludge server is already listening on {}",
                sock_path.display()
            ));
        }
        let _ = std::fs::remove_file(&sock_path);
        // A stale socket means a stale metadata file too. Leaving it
        // would let `server stop` SIGTERM whatever process now owns
        // that pid.
        if let Ok(meta) = paths::server_meta_path() {
            let _ = std::fs::remove_file(meta);
        }
    }

    SERVING.store(true, Ordering::Relaxed);
    let listener = UnixListener::bind(&sock_path)?;
    restrict_socket(&sock_path)?;

    let services = startup_services()?;
    // 8.10.0 (Linux): one clipboard handle for the server's life, so a
    // copy made in any session outlives its handle on X11. 8.10.2: on its
    // own thread - a display that never answers must not keep the server
    // from its accept loop (every client hung on the bound socket).
    crate::clipboard_hold::hold_in_background(|e| {
        eprintln!("kludge server: no clipboard ({e}); copies need a display");
    });
    // 7.1: a plaintext copy an unfinished upgrade kept is never removed
    // silently; the log names it and the command that removes it.
    if let Some(line) =
        kludge_storage::upgrade::rollback_leftover_line(&kludge_storage::default_db_path())
    {
        eprintln!("kludge server: {line}");
    }
    // 7.1.1: an older kludge's plaintext leftovers, one line each, never
    // removed.
    for line in crate::legacy_store::leftover_lines() {
        eprintln!("kludge server: {line}");
    }
    // Files never moved to ~/.klugutils/data/kludge: named, never moved.
    if let Some(line) = unmigrated {
        eprintln!("kludge server: {line}");
    }
    // The server's own background work - the index's upgrade pass and
    // git watch, the re-embed conversion - starts now and keeps ticking
    // with no session attached (sessions tick it too).
    services.background_tick(std::time::Instant::now());
    // 7.1: every log trimmed to its last hour (errors a day), now and
    // every 5 minutes, on the ticker's thread.
    let mut retention =
        crate::server_log::Retention::for_server(services.hub.debug().resolved_trace_path());
    let mut trim = move |now: std::time::Instant| {
        if cfg!(test) {
            return;
        }
        for line in retention.tick(now, std::time::SystemTime::now()) {
            eprintln!("kludge server: {line}");
        }
    };
    trim(std::time::Instant::now());
    crate::app::spawn_background_ticker_with(
        &services,
        crate::app::BACKGROUND_TICK,
        Some(Box::new(trim)),
    );
    let registry = Arc::new(Registry::new());

    std::fs::write(
        paths::server_meta_path()?,
        serde_json::to_vec(&ServerMeta {
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            protocol: PROTOCOL_VERSION,
        })?,
    )?;

    eprintln!(
        "kludge server {} listening on {} (pid {})",
        env!("CARGO_PKG_VERSION"),
        sock_path.display(),
        std::process::id()
    );

    install_shutdown_handler();
    spawn_shutdown_waker(sock_path.clone());
    let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut backoff = accept_backoff::AcceptBackoff::new();
    for stream in listener.incoming() {
        if SHUTDOWN_REQUESTED.load(Ordering::Relaxed) {
            break;
        }
        let stream = match stream {
            Ok(s) => {
                backoff.succeeded();
                s
            }
            // A signal landing while we were parked in `accept`.
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            // A failure that repeats (no file descriptors left) must not
            // spin a core or fill the log: wait, longer each time in a
            // row, and log at most once a minute.
            Err(e) => {
                let (wait, line) = backoff.failed(&e.to_string(), std::time::Instant::now());
                if let Some(line) = line {
                    eprintln!("{line}");
                }
                std::thread::sleep(wait);
                continue;
            }
        };
        // Only this user: the socket is 0600 in a 0700 dir already; the
        // peer's uid is checked as well (7.0). Logged with the uid only.
        let peer = peer_uid(&stream);
        // SAFETY: geteuid has no preconditions.
        if !peer_allowed(peer, unsafe { libc::geteuid() }) {
            eprintln!(
                "kludge server: refused a connection from uid {}",
                peer.map_or_else(|| "unknown".to_string(), |u| u.to_string())
            );
            continue;
        }
        let services = services.clone();
        let registry = registry.clone();
        let shutdown = shutdown.clone();
        // Handshake on its own thread: a client that connects and then
        // stalls must not block everybody else's attach.
        std::thread::Builder::new()
            .name("kludge-accept".into())
            .spawn(move || {
                match handle_connection(stream, services, registry, shutdown) {
                    Ok(()) => {}
                    // `server_running()` probes by connecting and
                    // dropping straight away, so an EOF before the
                    // handshake is the normal liveness check, not a
                    // fault worth logging.
                    Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {}
                    Err(e) => eprintln!("kludge server: connection ended: {e}"),
                }
            })
            .ok();
    }

    // Tell every session to wind down, then give them a moment to run
    // `checkpoint_session` — that's what makes the next launch come
    // back where the user left off, so it's worth waiting for.
    eprintln!("kludge server: shutting down {} session(s)", registry.len());
    shutdown.store(true, Ordering::Relaxed);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while registry.len() > 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    // Every `issei launch` this server started - a session's still
    // stopping, one `<leader> d l` left running - stops before the server
    // goes: Issei puts the `.env` files back on its clean stop (8.19.1).
    let (n, all) = services.debug_sets.stop_every_launch(SHUTDOWN_LAUNCH_WAIT);
    if n > 0 {
        eprintln!(
            "kludge server: stopped {n} issei launch(es){}",
            if all {
                ""
            } else {
                " (some still stopping; issei finishes on its own)"
            }
        );
    }

    let _ = std::fs::remove_file(&sock_path);
    let _ = std::fs::remove_file(paths::server_meta_path()?);
    eprintln!("kludge server: stopped");
    crate::server_log::flush();
    Ok(())
}

/// Handshake one client and hand it to a session.
fn handle_connection(
    stream: UnixStream,
    services: Arc<Services>,
    registry: Arc<Registry>,
    shutdown: Arc<std::sync::atomic::AtomicBool>,
) -> io::Result<()> {
    let mut reader = stream.try_clone()?;
    let mut writer = stream;

    // Handshake: Hello -> Welcome(settings) -> [Caps -> Attached]. The
    // client can't probe its terminal until it has the settings (the
    // image-protocol probe is skipped for `halfblocks`), so its caps come
    // after Welcome, and the session is spawned and registered before
    // `Attached` — the one message after which frames flow.
    let hello: ClientMsg = kludge_ipc::read_msg(&mut reader)?;
    let ClientMsg::Hello {
        protocol,
        binary_version,
        cwd,
        shell,
        attach,
    } = hello
    else {
        refuse(&mut writer, "expected Hello as the first message")?;
        return Ok(());
    };

    // Client and server come from the same binary, so a mismatch means
    // a stale daemon is still running after a rebuild. Say so plainly —
    // this is the single most common snag while developing.
    if protocol != PROTOCOL_VERSION {
        refuse(
            &mut writer,
            &format!(
                "protocol mismatch: server speaks v{PROTOCOL_VERSION} (kludge {}), \
                 client speaks v{protocol} (kludge {binary_version}). \
                 Run `kludge server restart`.",
                env!("CARGO_PKG_VERSION"),
            ),
        )?;
        return Ok(());
    }

    // A resume that can't work is refused before the client probes.
    if let Attach::Resume(id) = attach
        && let Some(reason) = resume_refusal(&registry, id)
    {
        refuse(&mut writer, &reason)?;
        return Ok(());
    }

    kludge_ipc::write_msg(
        &mut writer,
        &ServerMsg::Welcome {
            sessions: registry.list(),
            client: client_settings(&services),
        },
    )?;
    writer.flush()?;

    match attach {
        Attach::Control => {
            let request: ClientMsg = kludge_ipc::read_msg(&mut reader)?;
            let reply = handle_control(request, &services, &registry);
            kludge_ipc::write_msg(&mut writer, &reply)?;
            writer.flush()
        }
        Attach::ListOnly => Ok(()),
        Attach::Resume(id) => {
            let Some(term) = read_caps(&mut reader, &mut writer)? else {
                return Ok(());
            };
            // Checked again: another client may have attached while this
            // one was probing.
            if let Some(reason) = resume_refusal(&registry, id) {
                refuse(&mut writer, &reason)?;
                return Ok(());
            }
            let Some(handle) = registry.get(id) else {
                return Ok(());
            };
            kludge_ipc::write_msg(&mut writer, &ServerMsg::Attached { session_id: id })?;
            handle.attach_client(reader, writer, term);
            Ok(())
        }
        Attach::New => {
            let Some(term) = read_caps(&mut reader, &mut writer)? else {
                return Ok(());
            };
            let id = registry.allocate_id();
            // Spawn and register *before* writing Attached. Until
            // `attach_client` runs the session has no writer, so it
            // can't emit a frame ahead of Attached — and if spawning
            // panics, the client gets a closed socket (an error it can
            // report) rather than Attached followed by silence.
            let ctx = kludge_tab_api::SessionCtx::new(cwd.clone(), shell);
            let handle = spawn_session(
                id,
                cwd,
                ctx,
                term.clone(),
                services,
                registry.clone(),
                shutdown,
            );
            registry.insert(handle.clone());
            kludge_ipc::write_msg(&mut writer, &ServerMsg::Attached { session_id: id })?;
            handle.attach_client(reader, writer, term);
            Ok(())
        }
    }
}

/// Why `Attach::Resume(id)` can't proceed, if it can't.
fn resume_refusal(registry: &Registry, id: SessionId) -> Option<String> {
    match registry.get(id) {
        None => Some(format!("no session {id}")),
        Some(h) if h.attached() => Some(format!(
            "session {id} is already attached to another client"
        )),
        Some(_) => None,
    }
}

fn refuse(writer: &mut UnixStream, reason: &str) -> io::Result<()> {
    kludge_ipc::write_msg(
        writer,
        &ServerMsg::Refused {
            reason: reason.to_string(),
        },
    )?;
    writer.flush()
}

/// Set by [`serve`] before it binds: the socket answering then is this
/// process, not an older server holding the store.
static SERVING: AtomicBool = AtomicBool::new(false);

/// The version of another server that answers the socket and is not
/// this build, if one runs - a plaintext store is not encrypted under it
/// (`kludge_storage::key::OLDER_SERVER_RUNNING`). This process's own
/// server, and a server of this version, never count.
pub fn older_server_version() -> Option<String> {
    if SERVING.load(Ordering::Relaxed) || !server_running() {
        return None;
    }
    match server_meta() {
        Some(m) if m.pid == std::process::id() => None,
        Some(m) if m.version == env!("CARGO_PKG_VERSION") => None,
        Some(m) => Some(m.version),
        None => Some("(unknown version)".into()),
    }
}

/// Whether a connection from `peer` (its effective uid, `None` when it
/// could not be read) may talk to a server running as `me`: the same
/// user only.
pub fn peer_allowed(peer: Option<u32>, me: u32) -> bool {
    peer == Some(me)
}

/// The effective uid of the process at the other end of `stream`.
#[cfg(any(target_os = "macos", target_os = "freebsd", target_os = "openbsd"))]
pub fn peer_uid(stream: &UnixStream) -> Option<u32> {
    use std::os::fd::AsRawFd;
    let mut uid: libc::uid_t = 0;
    let mut gid: libc::gid_t = 0;
    // SAFETY: a connected socket fd and two valid out-pointers.
    let rc = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
    (rc == 0).then_some(uid)
}

/// The effective uid of the process at the other end of `stream`.
#[cfg(target_os = "linux")]
pub fn peer_uid(stream: &UnixStream) -> Option<u32> {
    use std::os::fd::AsRawFd;
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: a connected socket fd; `cred` / `len` sized for SO_PEERCRED.
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    (rc == 0).then_some(cred.uid)
}

/// The effective uid of the process at the other end of `stream`.
#[cfg(not(any(
    target_os = "macos",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "linux"
)))]
pub fn peer_uid(_stream: &UnixStream) -> Option<u32> {
    None
}

/// True when a server is listening right now.
pub fn server_running() -> bool {
    // The path only: a probe creates no directory.
    match paths::runtime_dir_path() {
        Ok(d) => {
            let p = d.join("server.sock");
            p.exists() && UnixStream::connect(&p).is_ok()
        }
        Err(_) => false,
    }
}

/// Read the running server's metadata, if any.
pub fn server_meta() -> Option<ServerMeta> {
    let path = paths::runtime_dir_path().ok()?.join("server.json");
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

#[cfg(unix)]
fn restrict_socket(path: &std::path::Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    // Anyone who can open this socket gets a kludge session: the
    // filesystem via the explorer, agent credentials, the vault viewer.
    // Owner-only, always.
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    use kludge_ipc::TermCaps;

    use super::*;
    use crate::app::test_support::test_services;

    /// 7.0: only this user's processes may talk to the server.
    #[test]
    fn a_peer_of_another_uid_is_refused() {
        assert!(peer_allowed(Some(501), 501));
        assert!(!peer_allowed(Some(0), 501), "not even root");
        assert!(!peer_allowed(Some(502), 501));
        assert!(!peer_allowed(None, 501), "an unreadable peer is refused");
        let (a, _b) = UnixStream::pair().unwrap();
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        assert_eq!(peer_uid(&a), Some(me));
        assert!(peer_allowed(peer_uid(&a), me));
    }

    fn caps() -> TermCaps {
        TermCaps {
            cols: 80,
            rows: 24,
            image_protocol: "halfblocks".into(),
            font_size: (0, 0),
            bracketed_paste: false,
            glyph_widths: Default::default(),
        }
    }

    fn spawn(registry: &Arc<Registry>, services: &Arc<Services>) -> Arc<SessionHandle> {
        let dir = crate::search::test_dir("end-session");
        let id = registry.allocate_id();
        let ctx = kludge_tab_api::SessionCtx::new(dir.clone(), "sh".into());
        let handle = spawn_session(
            id,
            dir,
            ctx,
            caps(),
            services.clone(),
            registry.clone(),
            Arc::new(AtomicBool::new(false)),
        );
        registry.insert(handle.clone());
        handle
    }

    /// Bind a fake client to `handle`. Returns a receiver that sees
    /// every message the server sends it, so the socket never fills.
    fn attach(handle: &SessionHandle) -> std::sync::mpsc::Receiver<ServerMsg> {
        let (server_end, client_end) = UnixStream::pair().expect("socketpair");
        handle.attach_client(server_end.try_clone().expect("clone"), server_end, caps());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut r = client_end;
            while let Ok(msg) = kludge_ipc::read_msg::<_, ServerMsg>(&mut r) {
                if tx.send(msg).is_err() {
                    return;
                }
            }
        });
        rx
    }

    #[test]
    fn ending_a_session_removes_it_from_the_registry_and_the_list() {
        let services = test_services();
        let registry = Arc::new(Registry::new());
        let a = spawn(&registry, &services);
        let b = spawn(&registry, &services);
        assert_eq!(registry.list().len(), 2);

        let reply = handle_control(ClientMsg::EndSession { id: a.id }, &services, &registry);
        assert_eq!(reply, ServerMsg::Ended { ids: vec![a.id] });
        let listed: Vec<SessionId> = registry.list().iter().map(|s| s.id).collect();
        assert_eq!(listed, vec![b.id], "only the other session is left");
        assert!(registry.get(a.id).is_none());

        let again = handle_control(ClientMsg::EndSession { id: a.id }, &services, &registry);
        assert!(
            matches!(again, ServerMsg::Refused { .. }),
            "an ended id is unknown"
        );
        handle_control(ClientMsg::EndSession { id: b.id }, &services, &registry);
    }

    #[test]
    fn end_detached_leaves_attached_sessions() {
        let services = test_services();
        let registry = Arc::new(Registry::new());
        let attached = spawn(&registry, &services);
        let d1 = spawn(&registry, &services);
        let d2 = spawn(&registry, &services);
        let client = attach(&attached);
        assert!(attached.attached());

        let reply = handle_control(ClientMsg::EndDetached, &services, &registry);
        let ServerMsg::Ended { mut ids } = reply else {
            panic!("expected Ended, got {reply:?}");
        };
        ids.sort();
        assert_eq!(ids, vec![d1.id, d2.id]);
        let listed: Vec<SessionInfo> = registry.list();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, attached.id);
        assert!(listed[0].attached);

        // Ending an attached session tells its client to quit.
        handle_control(
            ClientMsg::EndSession { id: attached.id },
            &services,
            &registry,
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut saw_quit = false;
        while std::time::Instant::now() < deadline {
            match client.recv_timeout(Duration::from_millis(100)) {
                Ok(ServerMsg::Quit { .. }) => {
                    saw_quit = true;
                    break;
                }
                Ok(_) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => break,
            }
        }
        assert!(saw_quit, "the attached client is told to quit");
        assert!(registry.list().is_empty());
    }

    /// Measurement driver, not a check: attach to the daemon at
    /// `paths::socket_path()` over the real protocol, run one `!search`
    /// (a semantic query) and detach. No pty, so no phantom keys. Run
    /// against an *isolated* daemon only:
    /// `XDG_RUNTIME_DIR=/tmp/kx/run HOME=/tmp/kx/home cargo test -p
    /// kludge-core -- --ignored drive_one_semantic_search`.
    #[test]
    #[ignore]
    fn drive_one_semantic_search() {
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
        let path = paths::socket_path().expect("socket path");
        assert!(
            path.starts_with("/tmp") || path.starts_with("/private/tmp"),
            "refusing to drive a non-isolated daemon at {}",
            path.display()
        );
        let mut stream = UnixStream::connect(&path).expect("connect");
        kludge_ipc::write_msg(
            &mut stream,
            &ClientMsg::Hello {
                protocol: PROTOCOL_VERSION,
                binary_version: env!("CARGO_PKG_VERSION").into(),
                cwd: std::env::temp_dir(),
                shell: "sh".into(),
                attach: Attach::New,
            },
        )
        .unwrap();
        let _welcome: ServerMsg = kludge_ipc::read_msg(&mut stream).unwrap();
        kludge_ipc::write_msg(&mut stream, &ClientMsg::Caps(caps())).unwrap();
        let mut reader = stream.try_clone().unwrap();
        std::thread::spawn(
            move || while kludge_ipc::read_msg::<_, ServerMsg>(&mut reader).is_ok() {},
        );
        let key = |s: &mut UnixStream, code: KeyCode| {
            let ev = Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
            kludge_ipc::write_msg(s, &ClientMsg::Input(ev)).unwrap();
            std::thread::sleep(Duration::from_millis(30));
        };
        std::thread::sleep(Duration::from_millis(500));
        key(&mut stream, KeyCode::Char('i'));
        for c in "!search lazy model loading".chars() {
            key(&mut stream, KeyCode::Char(c));
        }
        key(&mut stream, KeyCode::Enter);
        std::thread::sleep(Duration::from_secs(10));
        let _ = kludge_ipc::write_msg(&mut stream, &ClientMsg::Detach);
    }

    /// The v5 handshake: Hello -> Welcome carrying the image-protocol
    /// setting -> Caps -> Attached, with the session registered before
    /// Attached; list / control connections stop after Welcome.
    #[test]
    fn handshake_sends_settings_before_caps() {
        let mut cfg = kludge_config::Config::default();
        cfg.explorer.image_protocol = "halfblocks".into();
        let services = crate::app::test_support::test_services_with(cfg);
        let registry = Arc::new(Registry::new());
        let dir = crate::search::test_dir("handshake");

        let connect = |attach: Attach| {
            let (server_end, mut client) = UnixStream::pair().expect("socketpair");
            let (svc, reg) = (services.clone(), registry.clone());
            let t = std::thread::spawn(move || {
                handle_connection(server_end, svc, reg, Arc::new(AtomicBool::new(false)))
            });
            kludge_ipc::write_msg(
                &mut client,
                &ClientMsg::Hello {
                    protocol: PROTOCOL_VERSION,
                    binary_version: "test".into(),
                    cwd: dir.clone(),
                    shell: "sh".into(),
                    attach,
                },
            )
            .unwrap();
            (client, t)
        };

        let (mut c, t) = connect(Attach::New);
        let ServerMsg::Welcome { sessions, client } = kludge_ipc::read_msg(&mut c).unwrap() else {
            panic!("expected Welcome first");
        };
        assert_eq!(client.image_protocol, "halfblocks");
        assert!(sessions.is_empty());
        assert_eq!(registry.len(), 0, "no session before Caps");
        kludge_ipc::write_msg(&mut c, &ClientMsg::Caps(caps())).unwrap();
        let ServerMsg::Attached { session_id } = kludge_ipc::read_msg(&mut c).unwrap() else {
            panic!("expected Attached");
        };
        t.join().unwrap().unwrap();
        assert!(
            registry.get(session_id).is_some(),
            "registered by the time Attached arrives"
        );

        // A list-only connection ends at Welcome.
        let (mut l, t) = connect(Attach::ListOnly);
        let ServerMsg::Welcome { sessions, .. } = kludge_ipc::read_msg(&mut l).unwrap() else {
            panic!("expected Welcome");
        };
        assert_eq!(sessions.len(), 1);
        t.join().unwrap().unwrap();

        // Resuming a session that is attached is refused before Welcome.
        let (mut r, t) = connect(Attach::Resume(session_id));
        assert!(matches!(
            kludge_ipc::read_msg::<_, ServerMsg>(&mut r).unwrap(),
            ServerMsg::Refused { .. }
        ));
        t.join().unwrap().unwrap();

        drop(c);
        handle_control(
            ClientMsg::EndSession { id: session_id },
            &services,
            &registry,
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A client that sends `OpenTab { name }` after `Attached`: the tab
    /// that ends up in front (`Tab::name`), waited on with a hang-catcher
    /// deadline only.
    #[cfg(any(feature = "tab-settings", feature = "tab-http"))]
    fn open_tab_lands_on(name: &str, targets: &[&str], expect: &str) -> String {
        let services = test_services();
        let registry = Arc::new(Registry::new());
        let dir = crate::search::test_dir("open-tab");
        let (server_end, mut c) = UnixStream::pair().expect("socketpair");
        let (svc, reg) = (services.clone(), registry.clone());
        let t = std::thread::spawn(move || {
            handle_connection(server_end, svc, reg, Arc::new(AtomicBool::new(false)))
        });
        kludge_ipc::write_msg(
            &mut c,
            &ClientMsg::Hello {
                protocol: PROTOCOL_VERSION,
                binary_version: "test".into(),
                cwd: dir.clone(),
                shell: "sh".into(),
                attach: Attach::New,
            },
        )
        .unwrap();
        let _welcome: ServerMsg = kludge_ipc::read_msg(&mut c).unwrap();
        kludge_ipc::write_msg(&mut c, &ClientMsg::Caps(caps())).unwrap();
        let ServerMsg::Attached { session_id } = kludge_ipc::read_msg(&mut c).unwrap() else {
            panic!("expected Attached");
        };
        t.join().unwrap().unwrap();
        let targets = targets.iter().map(|t| t.to_string()).collect();
        kludge_ipc::write_msg(
            &mut c,
            &ClientMsg::OpenTab {
                name: name.into(),
                targets,
            },
        )
        .unwrap();
        let mut reader = c.try_clone().unwrap();
        std::thread::spawn(
            move || while kludge_ipc::read_msg::<_, ServerMsg>(&mut reader).is_ok() {},
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let active = loop {
            let tab = registry
                .list()
                .into_iter()
                .find(|s| s.id == session_id)
                .map(|s| s.active_tab)
                .unwrap_or_default();
            if tab == expect || std::time::Instant::now() > deadline {
                break tab;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        handle_control(
            ClientMsg::EndSession { id: session_id },
            &services,
            &registry,
        );
        let _ = std::fs::remove_dir_all(&dir);
        active
    }

    /// `kludge config edit` against a running server: a client that sends
    /// `OpenTab { "Settings" }` after `Attached` gets that tab in front.
    #[cfg(feature = "tab-settings")]
    #[test]
    fn open_tab_brings_the_named_tab_forward() {
        assert_eq!(open_tab_lands_on("Settings", &[], "Settings"), "Settings");
    }

    /// `kl h` against a running server: the client sends the tab's key
    /// (`OpenTab { "http" }`), and the session builds the lazy HTTP tab
    /// and brings it forward.
    #[cfg(feature = "tab-http")]
    #[test]
    fn kl_h_lands_on_the_http_tab() {
        let tab = kludge_tab_api::tab_for_arg("h").unwrap();
        assert_eq!(tab, "http");
        assert_eq!(open_tab_lands_on(tab, &[], "HTTP"), "HTTP");
        // `kludge --tab http --request <path> --profile <p>`: the targets
        // ride along; a miss still lands on the tab (its status says so).
        assert_eq!(
            open_tab_lands_on(tab, &["pin:nope", "request:api/nope"], "HTTP"),
            "HTTP"
        );
    }

    /// `kludge <file>` against a running server: a client that sends
    /// `OpenFiles` after `Attached` gets the Editor on that file; `:cq`
    /// ends the session and the client is told `Quit { code: 1 }`.
    #[test]
    fn open_files_edits_and_cq_quits_with_one() {
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
        let services = test_services();
        let registry = Arc::new(Registry::new());
        let dir = std::fs::canonicalize(crate::search::test_dir("open-files")).unwrap();
        let file = dir.join("MSG.txt");
        std::fs::write(&file, "\n# the message\n").unwrap();
        let (server_end, mut c) = UnixStream::pair().expect("socketpair");
        let (svc, reg) = (services.clone(), registry.clone());
        let t = std::thread::spawn(move || {
            handle_connection(server_end, svc, reg, Arc::new(AtomicBool::new(false)))
        });
        kludge_ipc::write_msg(
            &mut c,
            &ClientMsg::Hello {
                protocol: PROTOCOL_VERSION,
                binary_version: "test".into(),
                cwd: dir.clone(),
                shell: "sh".into(),
                attach: Attach::New,
            },
        )
        .unwrap();
        let _welcome: ServerMsg = kludge_ipc::read_msg(&mut c).unwrap();
        kludge_ipc::write_msg(&mut c, &ClientMsg::Caps(caps())).unwrap();
        let ServerMsg::Attached { session_id } = kludge_ipc::read_msg(&mut c).unwrap() else {
            panic!("expected Attached");
        };
        t.join().unwrap().unwrap();
        let targets = vec![kludge_ipc::OpenFileTarget {
            path: file.clone(),
            line: None,
            col: None,
        }];
        kludge_ipc::write_msg(&mut c, &ClientMsg::OpenFiles { targets }).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut reader = c.try_clone().unwrap();
        std::thread::spawn(move || {
            while let Ok(msg) = kludge_ipc::read_msg::<_, ServerMsg>(&mut reader) {
                if tx.send(msg).is_err() {
                    return;
                }
            }
        });
        // Hang-catcher deadlines only: the session reports its tab and
        // buffers on each draw.
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let info = loop {
            let info = registry.list().into_iter().find(|s| s.id == session_id);
            let ready = info
                .as_ref()
                .is_some_and(|s| s.active_tab == "Editor" && s.buffers == 1);
            if ready || std::time::Instant::now() > deadline {
                break info;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let info = info.expect("the session is registered");
        assert_eq!((info.active_tab.as_str(), info.buffers), ("Editor", 1));
        for code in [
            KeyCode::Char(':'),
            KeyCode::Char('c'),
            KeyCode::Char('q'),
            KeyCode::Enter,
        ] {
            let ev = Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
            kludge_ipc::write_msg(&mut c, &ClientMsg::Input(ev)).unwrap();
        }
        let quit = loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(ServerMsg::Quit { code }) => break Some(code),
                Ok(_) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    if std::time::Instant::now() < deadline => {}
                Err(_) => break None,
            }
        };
        assert_eq!(
            quit,
            Some(1),
            ":cq reaches the client as Quit {{ code: 1 }}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `kludge config import` against a running server: saved, reloaded,
    /// announced; a bad document is refused and nothing changes.
    #[test]
    fn config_put_saves_and_reloads() {
        let services = test_services();
        let registry = Arc::new(Registry::new());
        let g0 = services.hub.generation();
        let bad = handle_control(
            ClientMsg::ConfigPut {
                doc: "config".into(),
                text: "[editor]\ntab_width = \"x\"\n".into(),
            },
            &services,
            &registry,
        );
        assert!(matches!(bad, ServerMsg::Refused { .. }), "{bad:?}");
        assert_eq!(services.hub.generation(), g0);

        let ok = handle_control(
            ClientMsg::ConfigPut {
                doc: "config".into(),
                text: "[editor]\ntab_width = 3\n".into(),
            },
            &services,
            &registry,
        );
        assert_eq!(ok, ServerMsg::ConfigPutOk { warnings: vec![] });
        assert_eq!(services.hub.generation(), g0 + 1);
        assert_eq!(services.config().editor.tab_width, 3);
        assert_eq!(
            services.hub.store().load("config").unwrap().as_deref(),
            Some("[editor]\ntab_width = 3\n")
        );
        kludge_tab_api::overlay::set_background(kludge_tab_api::overlay::rgb(
            kludge_config::Config::default().ui.overlay_rgb(),
        ));
    }

    /// `kludge config bundle import` against a running server: a bad
    /// document refuses the whole bundle (nothing saved, no reload); a
    /// good one saves documents and profiles and reloads once.
    #[test]
    fn bundle_import_saves_and_reloads_once() {
        let services = test_services();
        let registry = Arc::new(Registry::new());
        let g0 = services.hub.generation();
        let text = "kludge_bundle = 1\n[docs]\nconfig = \"[editor]\\ntab_width = 5\\n\"\n\n[[profiles]]\nname = \"dev\"\n[[profiles.env]]\nkey = \"A\"\nvalue = \"1\"\n";
        let bad = handle_control(
            ClientMsg::BundleImport {
                text: text.replace("= 5", "= \\\"x\\\""),
                mode: "merge".into(),
                only: None,
            },
            &services,
            &registry,
        );
        match bad {
            ServerMsg::Refused { reason } => {
                assert!(reason.contains("document `config`"), "{reason}")
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(services.hub.generation(), g0);
        let env = kludge_storage::EnvStore::new(services.kv.clone());
        assert!(env.load("dev").unwrap().is_none(), "nothing saved");
        let ok = handle_control(
            ClientMsg::BundleImport {
                text: text.into(),
                mode: "merge".into(),
                only: None,
            },
            &services,
            &registry,
        );
        match ok {
            ServerMsg::BundleImportOk { lines } => {
                assert!(
                    lines.iter().any(|l| l.starts_with("config: added")),
                    "{lines:?}"
                )
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(services.hub.generation(), g0 + 1, "one reload");
        assert_eq!(services.config().editor.tab_width, 5);
        assert!(env.load("dev").unwrap().is_some());
        kludge_tab_api::overlay::set_background(kludge_tab_api::overlay::rgb(
            kludge_config::Config::default().ui.overlay_rgb(),
        ));
    }

    /// `kludge db` writes through a running server: the protections hold
    /// there too (no `drop` of `config/docs` without `force`).
    #[test]
    fn db_op_runs_in_the_server_and_keeps_the_protections() {
        let services = test_services();
        let registry = Arc::new(Registry::new());
        services.hub.store().save("config", "[editor]\n").unwrap();
        services.kv.put("scratch", b"a/1", b"x").unwrap();
        services.kv.put("scratch", b"a/2", b"x").unwrap();
        let refused = handle_control(
            ClientMsg::DbOp(kludge_ipc::DbOp::Drop {
                table: kludge_storage::DOCS_TABLE.into(),
                force: false,
            }),
            &services,
            &registry,
        );
        assert!(matches!(refused, ServerMsg::Refused { .. }), "{refused:?}");
        assert_eq!(services.kv.len(kludge_storage::DOCS_TABLE).unwrap(), 1);
        let ok = handle_control(
            ClientMsg::DbOp(kludge_ipc::DbOp::Delete {
                table: "scratch".into(),
                key: "a/".into(),
                prefix: true,
            }),
            &services,
            &registry,
        );
        match ok {
            ServerMsg::DbOpOk { lines } => {
                assert_eq!(lines[0], "deleted 2 row(s) from `scratch`")
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(services.kv.len("scratch").unwrap(), 0);
    }

    /// `kludge kg index` against a running server: the shared index runs
    /// it (the session-shared embedder), one result per root, `--all`
    /// (no roots) covers the indexed ones, a chat line says so.
    #[test]
    fn kg_index_runs_in_the_server_on_the_shared_index() {
        let services = crate::app::test_support::test_services_with_embed(
            Default::default(),
            Arc::new(kludge_agents::embeddings::EmbeddingClient::with_fake_model(
                Duration::ZERO,
                Duration::ZERO,
            )),
        );
        let registry = Arc::new(Registry::new());
        let root = crate::search::test_dir("kg-srv");
        std::fs::write(root.join("a.py"), "def load_user(uid):\n    return uid\n").unwrap();
        let canon = kludge_agents::index::canonical_root(&root);
        let reply = handle_control(
            ClientMsg::KgIndex {
                roots: vec![canon.clone()],
                reset: false,
            },
            &services,
            &registry,
        );
        let ServerMsg::KgIndexed(runs) = reply else {
            panic!("{reply:?}")
        };
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].0, canon);
        let st = runs[0].1.as_ref().unwrap();
        assert_eq!((st.files_indexed, st.symbols), (1, 1), "{st:?}");
        assert!(services.index.chunk_count() > 0);
        assert_eq!(services.index.symbol(None, "load_user").len(), 1);
        // No roots = every root; a reset first re-cuts it.
        let ServerMsg::KgIndexed(runs) = handle_control(
            ClientMsg::KgIndex {
                roots: Vec::new(),
                reset: true,
            },
            &services,
            &registry,
        ) else {
            panic!()
        };
        assert_eq!(runs.len(), 1);
        assert_eq!(
            runs[0].1.as_ref().unwrap().files_indexed,
            1,
            "re-cut after the reset"
        );
        assert!(
            services
                .chat
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .transcript_contains("kg: indexed 1 of 1 root(s) from the CLI (index reset first)")
        );
    }

    /// `kludge notes add` against a running server: the note is made in
    /// the server's store (its embedder), its code link lands in
    /// `notes/code_links`; no title is refused. A hub row in `kg/repos`
    /// becomes its `repo: <name>` note after an index run
    /// (`Services::after_index`, which the NotesAdd handler calls; the KgIndex handler runs the `IndexUpgrade` hook), and the
    /// decision is listed there.
    #[cfg(feature = "tab-notes")]
    #[test]
    fn notes_add_and_the_hub_notes_run_in_the_server() {
        let services = crate::app::test_support::test_services_with_embed(
            Default::default(),
            Arc::new(kludge_agents::embeddings::EmbeddingClient::with_fake_model(
                Duration::ZERO,
                Duration::ZERO,
            )),
        );
        let registry = Arc::new(Registry::new());
        let note = kludge_ipc::NoteDraft {
            title: "Decision: one actor".into(),
            template: Some("decision".into()),
            links: vec!["api:src/app.py#main".into()],
            ..Default::default()
        };
        let reply = handle_control(ClientMsg::NotesAdd { note }, &services, &registry);
        let ServerMsg::NoteAdded { id } = reply else {
            panic!("{reply:?}")
        };
        let rows = services.vec.list(kludge_storage::NOTES_TABLE, 100).unwrap();
        let (_, p) = rows.iter().find(|(i, _)| *i == id).expect("the note");
        assert_eq!(p["tags"], serde_json::json!(["decision", "repo:api"]));
        let links = kludge_tab_api::code_links::rows_from(
            services
                .kv
                .iter(kludge_tab_api::code_links::TABLE, 0, 100)
                .unwrap(),
        );
        assert_eq!(links.len(), 1);
        let bad = handle_control(
            ClientMsg::NotesAdd {
                note: kludge_ipc::NoteDraft::default(),
            },
            &services,
            &registry,
        );
        assert!(matches!(bad, ServerMsg::Refused { .. }), "{bad:?}");

        // A hub row, as an index run writes it.
        let hub = kludge_kg::RepoHub {
            name: "api".into(),
            root: "/src/api".into(),
            indexed_at: 1,
            ..Default::default()
        };
        services
            .kv
            .put(
                kludge_kg::REPOS_TABLE,
                b"/src/api",
                &serde_json::to_vec(&hub).unwrap(),
            )
            .unwrap();
        assert_eq!(services.after_index(), 1);
        let rows = services.vec.list(kludge_storage::NOTES_TABLE, 100).unwrap();
        let (_, h) = rows
            .iter()
            .find(|(_, p)| p["title"] == "repo: api")
            .expect("the hub note");
        assert!(
            h["body_md"]
                .as_str()
                .unwrap()
                .contains("## Decisions\n- [[Decision: one actor]]")
        );
        assert_eq!(services.after_index(), 0, "unchanged: nothing written");
    }

    /// Pluck's question: with a server running, is the import saved and
    /// visible to a separate `kludge http ls` process by the time `import`
    /// exits 0? The handler writes before it replies, so the reply means
    /// the row is in the file: a separate read-only open of the store (what
    /// `http ls` / the completion do from another process) lists it at
    /// once. A taken `--name` is refused with nothing written; `replace`
    /// overwrites; the reason names the flag.
    #[cfg(feature = "tab-http")]
    #[test]
    fn http_curl_import_is_saved_before_the_reply() {
        let dir = crate::search::test_dir("curl-import-server");
        let services = crate::app::test_support::test_services_in(&dir);
        let registry = Arc::new(Registry::new());
        let req = |name: Option<&str>, replace: bool| {
            ClientMsg::HttpCurlImport(kludge_ipc::CurlImport {
                text: "curl -H 'Authorization: Bearer tok-SECRET' https://h.test/v1/items".into(),
                collection: Some("shop".into()),
                folder: Some("orders/new".into()),
                name: name.map(String::from),
                replace,
                entry: None,
                profile: None,
            })
        };
        let g = kludge_tab_http::import::collections_generation();
        let reply = handle_control(req(Some("list items"), false), &services, &registry);
        let done = match reply {
            ServerMsg::HttpCurlImported(d) => d,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            done,
            kludge_ipc::CurlImported {
                collection: "shop".into(),
                folder: Some("orders/new".into()),
                name: "list items".into(),
                path: "shop/orders/new/list items".into(),
                created_collection: true,
                replaced: false,
                kind: "request".into(),
                matched: None,
                entry: None,
                vars: Vec::new(),
                headers: Vec::new(),
                dropped: vec!["Authorization".into()],
                body: false,
                updated: false,
            }
        );
        assert!(kludge_tab_http::import::collections_generation() > g);
        // Another process's view: a read-only open of the same file, and
        // `http ls`'s own listing over it.
        let ro: Arc<dyn kludge_storage::KvStore> =
            Arc::new(kludge_storage::SqliteStore::open_read_only(dir.join("kludge.db")).unwrap());
        let rt = crate::app::test_support::runtime();
        let rows = kludge_tab_http::list_headless(ro, rt.clone(), "").unwrap();
        let row = rows
            .iter()
            .find(|r| r.path == done.path)
            .unwrap_or_else(|| panic!("{} in {rows:?}", done.path));
        assert_eq!(row.url, "https://h.test/v1/items");
        // Taken: refused, nothing written; replace overwrites.
        let before = services.kv.iter("http/collections", 0, usize::MAX).unwrap();
        match handle_control(req(Some("list items"), false), &services, &registry) {
            ServerMsg::Refused { reason } => assert_eq!(
                reason,
                "request `list items` already exists in shop/orders/new (--replace overwrites it)"
            ),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            services.kv.iter("http/collections", 0, usize::MAX).unwrap(),
            before
        );
        match handle_control(req(Some("list items"), true), &services, &registry) {
            ServerMsg::HttpCurlImported(d) => assert!(d.replaced && !d.created_collection),
            other => panic!("{other:?}"),
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 8.1: a curl that matches a request of the collection is saved as an
    /// entry before the reply (`kind` `entry`, the captured var, the
    /// dropped credential), no request added; `HttpEntryDelete` deletes it
    /// and moves the entries generation (the tabs' pickers re-read); an
    /// unknown entry is refused with the names.
    #[cfg(feature = "tab-http")]
    #[test]
    fn http_curl_entries_are_saved_and_deleted_through_the_server() {
        let dir = crate::search::test_dir("curl-entry-server");
        let services = crate::app::test_support::test_services_in(&dir);
        let registry = Arc::new(Registry::new());
        let mut c = kludge_tab_http::Collection {
            name: "flows".into(),
            ..Default::default()
        };
        let mut r = kludge_tab_http::SavedRequest {
            name: "executeFlow".into(),
            method: "POST".into(),
            url: "{{BASE}}/executeFlow/{{FLOW_ID}}".into(),
            ..Default::default()
        };
        r.timeout_ms = 1000;
        c.requests.push(r);
        kludge_tab_http::import::put_collection(&*services.kv, &c).unwrap();
        let reply = handle_control(
            ClientMsg::HttpCurlImport(kludge_ipc::CurlImport {
                text: "curl -X POST https://h.test/executeFlow/1234 -H 'Authorization: Bearer tok-SECRET' -H 'X-Tenant: acme'".into(),
                collection: Some("flows".into()),
                folder: None,
                name: None,
                replace: false,
                entry: Some("nightly".into()),
                profile: Some("dev".into()),
            }),
            &services,
            &registry,
        );
        let done = match reply {
            ServerMsg::HttpCurlImported(d) => d,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            (done.kind.as_str(), done.entry.as_deref(), done.matched.as_deref()),
            ("entry", Some("nightly"), Some("flows/executeFlow"))
        );
        assert_eq!(done.vars, [("FLOW_ID".to_string(), "1234".to_string())]);
        assert_eq!((done.headers.clone(), done.dropped.clone()), (vec!["X-Tenant".to_string()], vec!["Authorization".to_string()]));
        let ro = kludge_storage::SqliteStore::open_read_only(dir.join("kludge.db")).unwrap();
        assert_eq!(kludge_tab_http::entries::load_for(&ro, "flows").len(), 1);
        assert_eq!(
            kludge_tab_http::import::collections_json(&*services.kv).unwrap().len(),
            1
        );
        let g = kludge_tab_http::entries::entries_generation();
        match handle_control(
            ClientMsg::HttpEntryDelete {
                collection: "flows".into(),
                name: "NIGHTLY".into(),
            },
            &services,
            &registry,
        ) {
            ServerMsg::HttpEntryDeleted { collection, entry } => {
                assert_eq!((collection.as_str(), entry.as_str()), ("flows", "nightly"))
            }
            other => panic!("{other:?}"),
        }
        assert!(kludge_tab_http::entries::entries_generation() > g);
        assert!(kludge_tab_http::entries::load_for(&*services.kv, "flows").is_empty());
        match handle_control(
            ClientMsg::HttpEntryDelete {
                collection: "flows".into(),
                name: "nightly".into(),
            },
            &services,
            &registry,
        ) {
            ServerMsg::Refused { reason } => {
                assert_eq!(reason, "no entry `nightly` in flows (there are: none)")
            }
            other => panic!("{other:?}"),
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 8.9: `kludge http flows adopt` against a running server: the
    /// backup first, the request moved into Flows before the reply (a
    /// read-only open of the file sees it); a failing backup is refused
    /// with its reason and changes nothing.
    #[cfg(feature = "tab-http")]
    #[test]
    fn http_flows_adopt_moves_through_the_server_after_the_backup() {
        let dir = crate::search::test_dir("flows-adopt-server");
        let services = crate::app::test_support::test_services_in(&dir);
        let req = |name: &str, url: &str| kludge_tab_http::SavedRequest {
            name: name.into(),
            method: "POST".into(),
            url: url.into(),
            body: "{\"a\": 1}".into(),
            body_kind: kludge_tab_http::BodyKind::Json,
            ..Default::default()
        };
        let c = kludge_tab_http::Collection {
            name: "cfaas".into(),
            requests: vec![
                req("executeflow", "{{H}}/api/v1/executeFlow/{{FLOWID}}"),
                req("old", "{{H}}/api/v1/executeFlow/lit-9"),
            ],
            ..Default::default()
        };
        kludge_tab_http::import::put_collection(&*services.kv, &c).unwrap();
        match http_flows_adopt_with(&services, |_| Err("disk full".into())) {
            ServerMsg::Refused { reason } => assert_eq!(reason, "disk full"),
            other => panic!("{other:?}"),
        }
        assert!(kludge_tab_http::entries::load_all(&*services.kv).is_empty());
        let reply = http_flows_adopt_with(&services, |tag| Ok(format!("backup-{tag}")));
        let done = match reply {
            ServerMsg::HttpFlowsAdopted(d) => d,
            other => panic!("{other:?}"),
        };
        assert!(done.backup.as_deref().unwrap().starts_with("backup-flows-"));
        assert_eq!(done.moved.len(), 1);
        assert_eq!(
            (done.moved[0].request.as_str(), done.moved[0].flow.as_str()),
            ("cfaas/old", "lit-9")
        );
        let ro = kludge_storage::SqliteStore::open_read_only(dir.join("kludge.db")).unwrap();
        assert_eq!(
            kludge_tab_http::entries::load_for(&ro, "cfaas")[0].name,
            "lit-9"
        );
        let json = kludge_tab_http::import::collection_json(&ro, "cfaas")
            .unwrap()
            .unwrap();
        assert!(!json.contains("lit-9"), "{json}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// 8.4: `kludge http providers save` against a running server: saved
    /// before the reply (a read-only open of the file sees it), the
    /// providers generation moved (every open tab marks it on its next
    /// poll), a replace keeps the header and says so; an empty body is
    /// refused, nothing saved.
    #[cfg(feature = "tab-http")]
    #[test]
    fn http_provider_save_is_saved_before_the_reply() {
        let dir = crate::search::test_dir("provider-save-server");
        let services = crate::app::test_support::test_services_in(&dir);
        let registry = Arc::new(Registry::new());
        let g = kludge_tab_http::providers_generation();
        let save = |body: &str| {
            handle_control(
                ClientMsg::HttpProviderSave {
                    name: "getMarketMovers".into(),
                    body: body.into(),
                },
                &services,
                &registry,
            )
        };
        match save("{\"input\":{\"k\":\"{{API_KEY}}\"}}") {
            ServerMsg::HttpProviderSaved {
                name,
                replaced,
                bytes,
            } => assert_eq!((name.as_str(), replaced, bytes), ("getMarketMovers", false, 29)),
            other => panic!("{other:?}"),
        }
        assert!(kludge_tab_http::providers_generation() > g);
        let ro = kludge_storage::SqliteStore::open_read_only(dir.join("kludge.db")).unwrap();
        assert_eq!(
            kludge_tab_http::saved_provider_names(&ro),
            ["getMarketMovers"]
        );
        let row = |kv: &dyn kludge_storage::KvStore| -> serde_json::Value {
            serde_json::from_slice(&kv.get("http/providers", b"getMarketMovers").unwrap().unwrap())
                .unwrap()
        };
        assert_eq!(row(&ro)["body"], "{\"input\":{\"k\":\"{{API_KEY}}\"}}");
        let mut r = row(&*services.kv);
        r["header"] = serde_json::json!("ctx");
        services
            .kv
            .put("http/providers", b"getMarketMovers", r.to_string().as_bytes())
            .unwrap();
        match save("{}") {
            ServerMsg::HttpProviderSaved { replaced, bytes, .. } => {
                assert_eq!((replaced, bytes), (true, 2))
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(row(&*services.kv)["header"], "ctx");
        match save("  ") {
            ServerMsg::Refused { reason } => {
                assert_eq!(reason, "a provider save needs a name and a body")
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(row(&*services.kv)["body"], "{}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `kludge http import <url>` against a running server: the definition
    /// the CLI fetched is stored here before the reply (a read-only open
    /// of the file sees it); the same definition URL again updates that
    /// collection; a text that is not OpenAPI 3 is refused, nothing saved.
    #[cfg(feature = "tab-http")]
    #[test]
    fn http_url_import_is_saved_before_the_reply() {
        let dir = crate::search::test_dir("url-import-server");
        let services = crate::app::test_support::test_services_in(&dir);
        let registry = Arc::new(Registry::new());
        let spec = |summary: &str| {
            format!(
                r#"{{"openapi":"3.0.2","info":{{"title":"Shop API"}},"paths":{{"/items":{{"get":{{"tags":["items"],"summary":"{summary}"}}}},"/health":{{"get":{{"summary":"Health"}}}}}}}}"#
            )
        };
        let req = |text: String| {
            ClientMsg::HttpUrlImport(kludge_ipc::UrlImport {
                text,
                definition: "http://127.0.0.1:9/openapi.json".into(),
                source: "http://127.0.0.1:9/docs".into(),
            })
        };
        let done = match handle_control(req(spec("List items")), &services, &registry) {
            ServerMsg::HttpUrlImported(d) => d,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            done,
            kludge_ipc::UrlImported {
                collection: "Shop API".into(),
                source: "http://127.0.0.1:9/docs".into(),
                definition: "http://127.0.0.1:9/openapi.json".into(),
                created: true,
                requests: 2,
                added: 2,
                updated: 0,
                removed: 0,
                kept: 0,
                paths: vec!["Shop API/items/List items".into(), "Shop API/Health".into()],
            }
        );
        let ro: Arc<dyn kludge_storage::KvStore> =
            Arc::new(kludge_storage::SqliteStore::open_read_only(dir.join("kludge.db")).unwrap());
        let rt = crate::app::test_support::runtime();
        let rows = kludge_tab_http::list_headless(ro, rt.clone(), "").unwrap();
        let paths: Vec<&str> = rows.iter().map(|r| r.path.as_str()).collect();
        assert_eq!(paths, done.paths);
        assert_eq!(rows[0].url, "{{BASE}}/items");
        match handle_control(req(spec("All items")), &services, &registry) {
            ServerMsg::HttpUrlImported(d) => {
                assert!(!d.created && d.updated == 1 && d.added == 0, "{d:?}");
                assert_eq!(d.collection, "Shop API");
            }
            other => panic!("{other:?}"),
        }
        let before = services.kv.iter("http/collections", 0, usize::MAX).unwrap();
        assert_eq!(before.len(), 1);
        match handle_control(req("<html></html>".into()), &services, &registry) {
            ServerMsg::Refused { reason } => assert_eq!(
                reason,
                "not imported: http://127.0.0.1:9/openapi.json is not an OpenAPI 3 definition"
            ),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            services.kv.iter("http/collections", 0, usize::MAX).unwrap(),
            before
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `kludge http import` against a running server: the collection row
    /// is written through the server's store and the collections
    /// generation moves (every session's HTTP tab re-reads); a bad path is
    /// refused with nothing saved.
    #[cfg(feature = "tab-http")]
    #[test]
    fn http_import_saves_through_the_server() {
        let services = test_services();
        let registry = Arc::new(Registry::new());
        let bad = handle_control(
            ClientMsg::HttpImport {
                path: "/no/such/kludge/folder".into(),
                link: false,
            },
            &services,
            &registry,
        );
        assert!(matches!(bad, ServerMsg::Refused { .. }), "{bad:?}");
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../kludge-tab-http/tests/fixtures/postman-v21.json");
        let g = kludge_tab_http::import::collections_generation();
        let ok = handle_control(
            ClientMsg::HttpImport {
                path: fixture,
                link: false,
            },
            &services,
            &registry,
        );
        match ok {
            ServerMsg::HttpImportOk { summary, .. } => assert!(
                summary.starts_with("imported Petstore (Postman) (Postman v2.1): 3 request(s)"),
                "{summary}"
            ),
            other => panic!("{other:?}"),
        }
        assert!(kludge_tab_http::import::collections_generation() > g);
        let rows = services.kv.iter("http/collections", 0, usize::MAX).unwrap();
        assert!(rows.iter().any(|(k, _)| k == b"Petstore (Postman)"));
    }

    /// `kludge profile import` against a running server: merged into the
    /// profile (created when missing), the generation moves so sessions
    /// re-read; a bad line is refused with its number, nothing saved.
    #[test]
    fn env_put_merges_into_the_profile() {
        let services = test_services();
        let registry = Arc::new(Registry::new());
        let store = kludge_storage::EnvStore::new(services.kv.clone());
        store.prepare(); // what `startup_services` does
        let bad = handle_control(
            ClientMsg::EnvPut {
                profile: "dev".into(),
                section: "env".into(),
                text: "A=1\nNOEQUALS\n".into(),
            },
            &services,
            &registry,
        );
        match bad {
            ServerMsg::Refused { reason } => assert!(reason.contains("line 2"), "{reason}"),
            other => panic!("{other:?}"),
        }
        // Nothing saved: only the empty seeded cloud keys are there.
        assert!(
            store
                .load("dev")
                .unwrap()
                .unwrap()
                .env
                .iter()
                .all(|v| v.value.is_empty())
        );
        let g = kludge_storage::env_generation();
        let ok = handle_control(
            ClientMsg::EnvPut {
                profile: "dev".into(),
                section: "env".into(),
                text: "DB_URL=postgres://x\nexport API_TOKEN=t\n".into(),
            },
            &services,
            &registry,
        );
        assert_eq!(
            ok,
            ServerMsg::EnvPutOk {
                added: 2,
                replaced: 0,
                unchanged: 0
            }
        );
        assert!(kludge_storage::env_generation() > g);
        let dev = store.load("dev").unwrap().unwrap();
        assert_eq!(
            dev.get(kludge_storage::Section::Env, "DB_URL")
                .unwrap()
                .value,
            "postgres://x"
        );
        assert!(
            dev.get(kludge_storage::Section::Env, "API_TOKEN")
                .unwrap()
                .secret
        );
    }

    /// `kludge profile set` / `unset` against a running server
    /// (`EnvEdit`): saved in the server's store, the flag as asked; an
    /// unset with a missing key, or a profile that is not there, is
    /// refused with nothing saved and no profile created.
    #[test]
    fn env_edit_sets_and_unsets_through_the_server() {
        use kludge_ipc::{EnvEdit, EnvEdited};
        use kludge_storage::Section;
        let services = test_services();
        let registry = Arc::new(Registry::new());
        let store = kludge_storage::EnvStore::new(services.kv.clone());
        store.prepare();
        let set = |key: &str, value: &str, secret: Option<bool>| {
            handle_control(
                ClientMsg::EnvEdit {
                    profile: "dev".into(),
                    edit: EnvEdit::Set {
                        section: Some("http".into()),
                        key: key.into(),
                        value: value.into(),
                        secret,
                    },
                },
                &services,
                &registry,
            )
        };
        assert_eq!(
            set("API_KEY", "k-1", None),
            ServerMsg::EnvEditOk(EnvEdited::Set {
                section: "http".into(),
                key: "API_KEY".into(),
                secret: true,
                created: true,
            })
        );
        assert_eq!(
            set("API_KEY", "k-2", Some(false)),
            ServerMsg::EnvEditOk(EnvEdited::Set {
                section: "http".into(),
                key: "API_KEY".into(),
                secret: false,
                created: false,
            })
        );
        let v = store
            .load("dev")
            .unwrap()
            .unwrap()
            .get(Section::Http, "API_KEY")
            .cloned()
            .unwrap();
        assert_eq!((v.value.as_str(), v.secret), ("k-2", false));

        let unset = |profile: &str, keys: &[&str]| {
            handle_control(
                ClientMsg::EnvEdit {
                    profile: profile.into(),
                    edit: EnvEdit::Unset {
                        section: None,
                        keys: keys.iter().map(|k| k.to_string()).collect(),
                    },
                },
                &services,
                &registry,
            )
        };
        let before = store.load("dev").unwrap().unwrap();
        match unset("dev", &["API_KEY", "NOPE"]) {
            ServerMsg::Refused { reason } => assert!(reason.contains("`NOPE`"), "{reason}"),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            store.load("dev").unwrap().unwrap(),
            before,
            "nothing removed"
        );
        match unset("nope", &["A"]) {
            ServerMsg::Refused { reason } => assert!(reason.contains("`nope`"), "{reason}"),
            other => panic!("{other:?}"),
        }
        assert!(store.load("nope").unwrap().is_none(), "no profile created");
        assert_eq!(
            unset("dev", &["API_KEY"]),
            ServerMsg::EnvEditOk(EnvEdited::Unset {
                removed: vec![("http".into(), "API_KEY".into())],
            })
        );
        assert!(
            store
                .load("dev")
                .unwrap()
                .unwrap()
                .get(Section::Http, "API_KEY")
                .is_none()
        );
    }

    /// Measurement, not a gate: what `serve()` does between bind and
    /// accept (`startup_services`: the store, runtime, the config hub's
    /// import + load, `Services`), median of 9, in fresh isolated HOME +
    /// database files. Cold = empty store, warm = the same store again,
    /// upgrade = an empty store plus the four legacy files and a profile
    /// to import. Sets HOME / KLUDGE_DB_PATH, so run it alone:
    /// `CARGO_TARGET_DIR=target/probe cargo test --release -p kludge-core
    /// -- --ignored --exact server::tests::measure_server_startup
    /// --nocapture`.
    #[test]
    #[ignore]
    fn measure_server_startup() {
        let base = std::env::temp_dir().join(format!("kludge-startup-{}", std::process::id()));
        let time_in = |home: &std::path::Path| {
            // SAFETY: an ignored probe, run on its own.
            unsafe {
                std::env::set_var("HOME", home);
                std::env::set_var("KLUDGE_DB_PATH", home.join(".kludge").join("kludge.db"));
            }
            let t = std::time::Instant::now();
            let s = startup_services().unwrap();
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            drop(s);
            ms
        };
        let (mut cold, mut warm, mut upgrade) = (Vec::new(), Vec::new(), Vec::new());
        for i in 0..9 {
            let home = base.join(format!("h{i}"));
            std::fs::create_dir_all(&home).unwrap();
            cold.push(time_in(&home));
            warm.push(time_in(&home));
            let legacy = base.join(format!("u{i}"));
            let root = legacy.join(".kludge");
            std::fs::create_dir_all(root.join("profiles")).unwrap();
            std::fs::write(root.join("config.toml"), kludge_config::DEFAULT_TOML).unwrap();
            for d in ["keymaps", "debug", "rules"] {
                std::fs::write(
                    root.join(format!("{d}.toml")),
                    crate::config_hub::default_text(d),
                )
                .unwrap();
            }
            std::fs::write(
                root.join("profiles").join("work.toml"),
                "[editor]\ntab_width = 4\n",
            )
            .unwrap();
            upgrade.push(time_in(&legacy));
            assert!(root.join("imported").join("config.toml").is_file());
        }
        let med = |v: &mut Vec<f64>| {
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            v[v.len() / 2]
        };
        for (name, v) in [
            ("cold", &mut cold),
            ("warm", &mut warm),
            ("upgrade", &mut upgrade),
        ] {
            let m = med(v);
            eprintln!("STARTUP {name} median {m:.1} ms  all {v:.1?}");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A fake client bound to `handle` that answers `SwitchTo` the way the
    /// real one does (`client::switch_reply`) and reports every
    /// `Attached` it sees. Keys go through the returned writer.
    struct FakeClient {
        writer: Arc<Mutex<UnixStream>>,
        attached: std::sync::mpsc::Receiver<SessionId>,
    }

    impl FakeClient {
        fn attach(handle: &SessionHandle) -> Self {
            let (server_end, client_end) = UnixStream::pair().expect("socketpair");
            handle.attach_client(server_end.try_clone().expect("clone"), server_end, caps());
            let writer = Arc::new(Mutex::new(client_end.try_clone().unwrap()));
            let (tx, attached) = std::sync::mpsc::channel();
            let w = writer.clone();
            std::thread::spawn(move || {
                let mut r = client_end;
                while let Ok(msg) = kludge_ipc::read_msg::<_, ServerMsg>(&mut r) {
                    if let Some(reply) = crate::client::switch_reply(&msg) {
                        let mut w = w.lock().unwrap();
                        kludge_ipc::write_msg(&mut *w, &reply).unwrap();
                    }
                    if let ServerMsg::Attached { session_id } = msg
                        && tx.send(session_id).is_err()
                    {
                        return;
                    }
                }
            });
            Self { writer, attached }
        }

        fn keys(&self, s: &str) {
            use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
            let mut w = self.writer.lock().unwrap();
            for c in s.chars() {
                let code = match c {
                    '\n' => KeyCode::Enter,
                    c => KeyCode::Char(c),
                };
                let ev = Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
                kludge_ipc::write_msg(&mut *w, &ClientMsg::Input(ev)).unwrap();
            }
        }

        /// The next session this client was attached to (a hang-catcher
        /// deadline only).
        fn moved_to(&self) -> SessionId {
            self.attached
                .recv_timeout(Duration::from_secs(60))
                .expect("the client was never moved")
        }
    }

    /// Wait until `ok` holds for the registry's list (hang-catcher only).
    fn wait_list(registry: &Registry, ok: impl Fn(&[SessionInfo]) -> bool) -> Vec<SessionInfo> {
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        loop {
            let list = registry.list();
            if ok(&list) {
                return list;
            }
            assert!(std::time::Instant::now() < deadline, "registry never settled: {list:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Plan test 3: the session switcher over two sessions on the server
    /// harness (no pty). `<leader> <leader> <leader>` opens it in A; `j
    /// Enter` moves the client to B (`ClientMsg::Switch`): A stays
    /// registered, detached. From B, `n` starts C in B's cwd and moves
    /// there; `d y` on the detached A ends it.
    #[test]
    fn the_switcher_moves_the_client_and_starts_and_ends_sessions() {
        let services = test_services();
        let registry = Arc::new(Registry::new());
        let a = spawn(&registry, &services);
        let b = spawn(&registry, &services);
        let client = FakeClient::attach(&a);
        wait_list(&registry, |l| l.iter().any(|s| s.id == a.id && s.attached));

        client.keys("   j\n");
        assert_eq!(client.moved_to(), b.id);
        let list = wait_list(&registry, |l| {
            l.iter().any(|s| s.id == b.id && s.attached) && l.iter().any(|s| s.id == a.id && !s.attached)
        });
        assert_eq!(list.len(), 2, "A keeps running, detached: {list:?}");

        // `n`: a new session in B's cwd, and the client moves to it.
        client.keys("   n");
        let c = client.moved_to();
        assert!(c != a.id && c != b.id);
        // B's detach lands after C's attach (the hand-over releases
        // the old session once the client is on the new one), so wait
        // for both rather than asserting B right after C.
        let list = wait_list(&registry, |l| {
            l.len() == 3 && l.iter().all(|s| (s.id == c) == s.attached)
        });
        assert_eq!(
            list.iter().find(|s| s.id == c).unwrap().cwd,
            list.iter().find(|s| s.id == b.id).unwrap().cwd
        );

        // `d` on the detached A (the first row), `y`: ended.
        client.keys("   gdy");
        wait_list(&registry, |l| l.iter().all(|s| s.id != a.id));
        let left: Vec<SessionId> = registry.list().iter().map(|s| s.id).collect();
        assert_eq!(left, vec![b.id, c]);

        for id in [b.id, c] {
            handle_control(ClientMsg::EndSession { id }, &services, &registry);
        }
    }

    /// A switch to a session that has a client is refused by the reader
    /// (the race the switcher's own check can't close): the client stays.
    #[test]
    fn a_switch_to_an_attached_session_is_refused() {
        let services = test_services();
        let registry = Arc::new(Registry::new());
        let a = spawn(&registry, &services);
        let b = spawn(&registry, &services);
        let c = spawn(&registry, &services);
        let ca = FakeClient::attach(&a);
        let _cb = FakeClient::attach(&b);
        wait_list(&registry, |l| l.iter().filter(|s| s.attached).count() == 2);
        // Straight to the reader, as a stale switcher would: B has a
        // client, 999 is gone, the own id is no move; then the detached C,
        // which works. The reader takes them in order, so the first
        // `Attached` the client sees is C's: none of the others moved it.
        {
            let mut w = ca.writer.lock().unwrap();
            for to in [b.id, 999, a.id, c.id] {
                kludge_ipc::write_msg(&mut *w, &ClientMsg::Switch(to)).unwrap();
            }
        }
        assert_eq!(ca.moved_to(), c.id);
        let list = wait_list(&registry, |l| {
            l.iter().any(|s| s.id == a.id && !s.attached) && l.iter().any(|s| s.id == c.id && s.attached)
        });
        assert!(list.iter().any(|s| s.id == b.id && s.attached), "B keeps its client");
        for id in [a.id, b.id, c.id] {
            handle_control(ClientMsg::EndSession { id }, &services, &registry);
        }
    }

    /// Measurement: open the switcher (list + first frame) with 20
    /// sessions registered. PROBE line; the bound is a hang-catcher.
    #[test]
    fn probe_switcher_open_with_20_sessions() {
        let services = test_services();
        let registry = Arc::new(Registry::new());
        let handles: Vec<_> = (0..20).map(|_| spawn(&registry, &services)).collect();
        let dir = crate::search::test_dir("switch-probe");
        let mut app = crate::app::test_support::test_app(services.clone(), dir.clone());
        struct Fe(Arc<Registry>);
        impl crate::frontend::Frontend for Fe {
            fn draw(&mut self, _: &mut crate::app::App) -> io::Result<()> {
                Ok(())
            }
            fn next_event(&mut self, _: Duration) -> io::Result<Option<crossterm::event::Event>> {
                Ok(None)
            }
            fn run_op(&mut self, _: kludge_ipc::ClientOp) -> io::Result<crate::frontend::OpOutcome> {
                Ok(Default::default())
            }
            fn sessions(&mut self) -> Option<Vec<SessionInfo>> {
                Some(self.0.list())
            }
            fn session_id(&self) -> Option<SessionId> {
                Some(1)
            }
        }
        let mut fe = Fe(registry.clone());
        // Warm the frame (the tab's first render) so the probe measures
        // the switcher, not the editor's first draw.
        let _ = crate::app::test_support::snapshot(&mut app, 120, 40);
        let t = std::time::Instant::now();
        app.open_session_switch();
        app.service_session_switch(&mut fe);
        let listed = t.elapsed();
        let buf = crate::app::test_support::snapshot(&mut app, 120, 40);
        let took = t.elapsed();
        let text: String = buf.content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains(" sessions "), "{text}");
        assert_eq!(app.session_switch.as_ref().unwrap().lines().len(), 20);
        eprintln!(
            "PROBE session switcher open, 20 sessions: {:.2} ms to the first frame ({:.2} ms open + list)",
            took.as_secs_f64() * 1e3,
            listed.as_secs_f64() * 1e3
        );
        assert!(took < Duration::from_secs(10));
        for h in handles {
            handle_control(ClientMsg::EndSession { id: h.id }, &services, &registry);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Server start drops the expired OAuth tokens (a refresh token's row
    /// keeps only that) and leaves a good one alone, with one log line.
    #[cfg(feature = "tab-http")]
    #[test]
    fn startup_prunes_expired_oauth_tokens() {
        let dir = crate::search::test_dir("startup-oauth");
        let store = kludge_storage::SqliteStore::open(dir.join("kludge.db")).expect("sqlite");
        let kv: kludge_storage::KvHandle = Arc::new(store);
        let table = kludge_storage::HTTP_OAUTH_TOKENS_TABLE;
        let now = std::time::SystemTime::now();
        let secs = now
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let row = |access: &str, refresh: &str, exp: i64| {
            format!(
                r#"{{"access_token":"{access}","refresh_token":"{refresh}","expires_at":{exp},"fetched_at":{}}}"#,
                secs - 3700
            )
        };
        let good = row("a-good", "", secs + 3600);
        kv.put(table, b"preset:GOOD:1", good.as_bytes()).unwrap();
        kv.put(
            table,
            b"preset:OLD:1",
            row("a-old", "", secs - 100).as_bytes(),
        )
        .unwrap();
        kv.put(
            table,
            b"manual:old",
            row("a-m", "r-m", secs - 100).as_bytes(),
        )
        .unwrap();

        let lines = prepare_rows(&kv, now);
        assert!(
            lines.contains(
                &"oauth tokens: 1 expired removed, 1 kept for their refresh token".to_string()
            ),
            "{lines:?}"
        );
        assert!(lines.iter().all(|l| !l.contains("a-")), "{lines:?}");
        assert_eq!(
            kv.get(table, b"preset:GOOD:1").unwrap().as_deref(),
            Some(good.as_bytes())
        );
        assert_eq!(kv.get(table, b"preset:OLD:1").unwrap(), None);
        let kept: serde_json::Value =
            serde_json::from_slice(&kv.get(table, b"manual:old").unwrap().unwrap()).unwrap();
        assert_eq!(kept["access_token"], "");
        assert_eq!(kept["refresh_token"], "r-m");
        assert_eq!(kept["expires_at"], 0);
        // A second start has nothing to say about tokens.
        assert!(
            prepare_rows(&kv, now)
                .iter()
                .all(|l| !l.starts_with("oauth tokens")),
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn status_reports_sessions_model_and_threads() {
        let services = test_services();
        let registry = Arc::new(Registry::new());
        let s = spawn(&registry, &services);
        let ServerMsg::Status(st) = handle_control(ClientMsg::Status, &services, &registry) else {
            panic!("expected Status");
        };
        assert_eq!(st.sessions.len(), 1);
        assert!(!st.sessions[0].attached);
        // The default config embeds through ollama: no in-process model,
        // its dimension unknown until it embeds; no vector table yet.
        assert_eq!(st.model.backend, "ollama nomic-embed-text (dim unknown)");
        assert_eq!(st.model.state, "remote");
        assert_eq!(st.model.last_used_secs, None);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        assert!(st.threads > 1, "a live process has threads: {}", st.threads);
        handle_control(ClientMsg::EndSession { id: s.id }, &services, &registry);
    }

    /// `kludge server status`'s embeddings: the identity and state, then
    /// a line per vector table with its verdict - a notes table another
    /// model wrote is a MISMATCH, the code index the model's own is ok;
    /// a disabled embedder says why.
    #[test]
    fn status_names_the_embedder_and_each_vector_table() {
        let embed = Arc::new(
            kludge_agents::embeddings::EmbeddingClient::with_fake_model_named(
                "bge-small-en-v1.5",
                384,
            ),
        );
        let services = crate::app::test_support::test_services_with_embed(
            kludge_config::Config::default(),
            embed,
        );
        let row = |id: &str, dim: usize| kludge_storage::VectorRow {
            id: id.into(),
            embedding: vec![0.5; dim],
            payload: serde_json::json!({"title": id, "body_md": "x"}),
        };
        services
            .vec
            .upsert(
                kludge_storage::NOTES_TABLE,
                &[row("a", 768), row("b", 768), row("c", 768)],
            )
            .unwrap();
        kludge_storage::vec_meta::record(
            services.kv.as_ref(),
            kludge_storage::NOTES_TABLE,
            &kludge_storage::VecIdentity::new("ollama", "nomic-embed-text", 768),
        )
        .unwrap();
        services
            .vec
            .upsert(kludge_storage::CODER_CHUNKS_TABLE, &[row("k", 384)])
            .unwrap();
        kludge_storage::vec_meta::record(
            services.kv.as_ref(),
            kludge_storage::CODER_CHUNKS_TABLE,
            &services.embed.written(384),
        )
        .unwrap();
        let registry = Arc::new(Registry::new());
        let ServerMsg::Status(st) = handle_control(ClientMsg::Status, &services, &registry) else {
            panic!("expected Status");
        };
        assert_eq!(st.model.backend, "bundled bge-small-en-v1.5 (384-dim)");
        let lines: Vec<&str> = st.model.state.lines().collect();
        assert_eq!(
            lines,
            [
                "unloaded",
                "coder/index/chunks  1 row  384-dim  bge-small-en-v1.5  ok",
                "notes/items  3 rows  768-dim  nomic-embed-text  MISMATCH - queued",
            ]
        );
        let printed = crate::client::status_lines(&st);
        assert!(
            printed.contains(
                &"  embeddings: bundled bge-small-en-v1.5 (384-dim), unloaded".to_string()
            ),
            "{printed:?}"
        );
        assert!(
            printed.contains(
                &"    notes/items  3 rows  768-dim  nomic-embed-text  MISMATCH - queued"
                    .to_string()
            ),
            "{printed:?}"
        );
        // A disabled embedder says why.
        let mut config = kludge_config::Config::default();
        config.router.embeddings.backend = kludge_config::EmbeddingBackend::Disabled;
        let off = crate::app::test_support::test_services_with(config);
        let ServerMsg::Status(st) = handle_control(ClientMsg::Status, &off, &registry) else {
            panic!("expected Status");
        };
        assert_eq!(st.model.state, "disabled: embeddings disabled by config");
    }

    /// Services on a 384-dim bge model over 3 notes another model wrote
    /// at 768 - the scratch store the Pluck report used.
    fn mismatched_services() -> Arc<Services> {
        let embed = Arc::new(
            kludge_agents::embeddings::EmbeddingClient::with_fake_model_named(
                "bge-small-en-v1.5",
                384,
            ),
        );
        let services = crate::app::test_support::test_services_with_embed(
            kludge_config::Config::default(),
            embed,
        );
        let row = |id: &str| kludge_storage::VectorRow {
            id: id.into(),
            embedding: vec![0.5; 768],
            payload: serde_json::json!({"title": id, "body_md": "x"}),
        };
        services
            .vec
            .upsert(kludge_storage::NOTES_TABLE, &[row("a"), row("b"), row("c")])
            .unwrap();
        kludge_storage::vec_meta::record(
            services.kv.as_ref(),
            kludge_storage::NOTES_TABLE,
            &kludge_storage::VecIdentity::new("ollama", "nomic-embed-text", 768),
        )
        .unwrap();
        services
    }

    /// `kludge server status --json`: every part of the text, one for
    /// one, with a conversion in flight (the table's verdict
    /// `reembedding` with its progress, `reembed` saying so); the
    /// `server` part from `server.json`. The verb's contract: an unknown
    /// flag or a word is exit 2, no server is `{"server": null}` and
    /// exit 1, no `--json` is the text.
    #[test]
    fn status_json_has_every_part_and_the_running_reembed() {
        let services = mismatched_services();
        services
            .reembed
            .set_running(kludge_storage::NOTES_TABLE, "bge-small-en-v1.5", 1, 3);
        let registry = Arc::new(Registry::new());
        let ServerMsg::Status(st) = handle_control(ClientMsg::Status, &services, &registry) else {
            panic!("expected Status");
        };
        let lines: Vec<&str> = st.model.state.lines().collect();
        assert_eq!(
            lines,
            [
                "unloaded",
                "notes/items  3 rows  768-dim  nomic-embed-text  re-embedding 1/3",
            ]
        );
        let meta = ServerMeta {
            pid: 42,
            version: "6.8.1".into(),
            protocol: kludge_ipc::PROTOCOL_VERSION,
        };
        let v = crate::client::status_json(&st, Some(&meta));
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        for k in [
            "server",
            "sessions",
            "embeddings",
            "tables",
            "reembed",
            "index",
            "llm",
            "help_docs",
            "store",
            "threads",
        ] {
            assert!(keys.contains(&k), "{k}: {keys:?}");
        }
        assert_eq!(
            v["server"],
            serde_json::json!({"pid": 42, "version": "6.8.1", "protocol": kludge_ipc::PROTOCOL_VERSION})
        );
        assert_eq!(v["sessions"]["attached"], 0);
        assert_eq!(v["sessions"]["detached"], 0);
        assert_eq!(
            v["embeddings"],
            serde_json::json!({
                "backend": "bundled", "model": "bge-small-en-v1.5", "dim": 384,
                "state": "unloaded", "last_used_secs": null,
            })
        );
        assert_eq!(
            v["tables"],
            serde_json::json!([{
                "table": "notes/items", "rows": 3, "dim": 768,
                "model": "nomic-embed-text", "backend": "ollama",
                "verdict": "reembedding",
                "detail": "written by ollama nomic-embed-text at 768-dim, the active model makes 384",
                "state": null, "progress": {"done": 1, "total": 3},
            }])
        );
        assert_eq!(
            v["reembed"],
            serde_json::json!({
                "running": true, "table": "notes/items", "model": "bge-small-en-v1.5",
                "done": 1, "total": 3, "state": "running",
            })
        );
        assert_eq!(
            v["index"],
            serde_json::json!({"state": "none", "roots": 0, "detail": "", "progress": null})
        );
        for k in ["state", "model", "bytes", "compute", "error", "line"] {
            assert!(v["llm"].get(k).is_some(), "llm.{k}: {}", v["llm"]);
        }
        assert!(v["llm"]["line"].as_str().unwrap().starts_with("llm: "));
        assert!(v["store"].get("path").is_some() && v["store"].get("bytes").is_some());
        // The verb.
        let a = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let never = || -> color_eyre::Result<serde_json::Value> { panic!("not asked") };
        let out = crate::client::status_cmd(&a(&["--nope"]), true, never)
            .unwrap()
            .unwrap();
        assert_eq!(out.code(), 2);
        assert!(out.notes[0].contains("--nope"), "{:?}", out.notes);
        let out = crate::client::status_cmd(&a(&["extra"]), true, never)
            .unwrap()
            .unwrap();
        assert_eq!(out.code(), 2);
        let out = crate::client::status_cmd(&a(&["--json"]), false, never)
            .unwrap()
            .unwrap();
        assert_eq!(out.code(), 1);
        let none: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(none, serde_json::json!({"server": null}));
        assert!(
            crate::client::status_cmd(&a(&[]), true, never)
                .unwrap()
                .is_none()
        );
        let out = crate::client::status_cmd(&a(&["--json"]), true, || Ok(v.clone()))
            .unwrap()
            .unwrap();
        assert_eq!(out.code(), 0);
        let back: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(back, v);
    }

    /// `kludge embeddings check` against a server whose re-embed is
    /// running: the server's rows (`reembedding`, its progress), verdict
    /// `reembedding`, `re-embedding by the server: 1/3`, no fix, exit 0.
    /// The same store with no server: MISMATCH, the fix, exit 1.
    #[test]
    fn embeddings_check_reads_a_running_server() {
        let services = mismatched_services();
        services
            .reembed
            .set_running(kludge_storage::NOTES_TABLE, "bge-small-en-v1.5", 1, 3);
        let registry = Arc::new(Registry::new());
        let ServerMsg::Status(st) = handle_control(ClientMsg::Status, &services, &registry) else {
            panic!("expected Status");
        };
        let server: serde_json::Value = serde_json::from_str(&st.json).unwrap();
        let env = |server: Option<serde_json::Value>| crate::embeddings_cmd::CheckEnv {
            kv: services.kv.clone(),
            vec: services.vec.clone(),
            client: Arc::new(
                kludge_agents::embeddings::EmbeddingClient::with_fake_model_named(
                    "bge-small-en-v1.5",
                    384,
                ),
            ),
            rt: services.rt.clone(),
            server,
        };
        let out = crate::embeddings_cmd::check(&env(Some(server.clone())), true);
        assert_eq!(out.code(), 0, "{}", out.stdout);
        let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(v["verdict"], "reembedding");
        assert_eq!(v["fix"], serde_json::Value::Null);
        assert_eq!(v["server"], true);
        assert_eq!(v["tables"][0]["verdict"], "reembedding");
        assert_eq!(
            v["tables"][0]["progress"],
            serde_json::json!({"done": 1, "total": 3})
        );
        let text = crate::embeddings_cmd::check(&env(Some(server)), false).stdout;
        let lines: Vec<&str> = text.lines().collect();
        assert!(
            lines.contains(&"notes/items  3 rows  768-dim  nomic-embed-text  re-embedding 1/3"),
            "{lines:?}"
        );
        assert_eq!(
            lines.last(),
            Some(&"verdict: re-embedding by the server: 1/3")
        );
        // No server: the store alone - a mismatch to fix.
        let out = crate::embeddings_cmd::check(&env(None), true);
        assert_eq!(out.code(), 1);
        let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(v["verdict"], "mismatch");
        assert_eq!(v["tables"][0]["verdict"], "mismatch");
        assert!(
            v["fix"]
                .as_str()
                .unwrap()
                .starts_with("start or restart the server"),
            "{}",
            v["fix"]
        );
    }

    /// The Pluck report's disagreement: during a code index re-embed
    /// `kludge kg search` said `(0 repos left)` while `kludge server
    /// status` said `index: re-embedding (1/1)`. Both now read the
    /// store's record: the same `index: re-embedding (i/n repos, d/t
    /// chunks)`, mid-way and after a restart alike.
    #[test]
    fn kg_search_and_status_agree_during_a_reembed() {
        let services = mismatched_services();
        let repo = |tag: &str, file: &str, body: &str| {
            let d = kludge_agents::index::canonical_root(&crate::search::test_dir(tag));
            std::fs::write(d.join(file), body).unwrap();
            d
        };
        let a = repo("agree-a", "a.py", "def load_user(uid):\n    return uid\n");
        let b = repo("agree-b", "b.py", "def save_user(uid):\n    return uid\n");
        services.index.index_repo(&a).unwrap();
        services.index.index_repo(&b).unwrap();
        let before = services.index.chunk_count();
        let roots = services.index.reset_for_reembed().unwrap();
        services.index.index_repo(&roots[0]).unwrap();
        let registry = Arc::new(Registry::new());
        let ServerMsg::Status(st) = handle_control(ClientMsg::Status, &services, &registry) else {
            panic!("expected Status");
        };
        let status = st
            .index
            .lines()
            .find(|l| l.starts_with("index: re-embedding ("))
            .unwrap_or_else(|| panic!("{}", st.index))
            .to_string();
        let done = services.index.chunk_count();
        assert_eq!(
            status,
            format!("index: re-embedding (2/2 repos, {done}/{before} chunks)")
        );
        let kg = crate::kg_cmd::search_out(&services.index, "load_user", None, 5, false);
        assert_eq!(
            kg.notes[0],
            format!("{status} - results may be partial until it ends"),
            "{:?}",
            kg.notes
        );
        assert!(!kg.notes.iter().any(|n| n.contains("repos left")));
        let v: serde_json::Value = serde_json::from_str(&st.json).unwrap();
        assert_eq!(v["index"]["state"], "reembedding");
        assert_eq!(v["index"]["detail"], status);
        assert_eq!(
            v["index"]["progress"],
            serde_json::json!({
                "repos_done": 1, "repos_total": 2,
                "chunks_done": done, "chunks_total": before,
            })
        );
        let chunks = v["tables"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["table"] == kludge_storage::CODER_CHUNKS_TABLE)
            .unwrap();
        assert_eq!(chunks["verdict"], "reembedding");
        assert_eq!(
            chunks["progress"],
            serde_json::json!({"done": done, "total": before})
        );
        assert_eq!(v["reembed"]["table"], kludge_storage::CODER_CHUNKS_TABLE);
        // The last root ends it: both say nothing about a re-embed.
        services.index.index_repo(&roots[1]).unwrap();
        let ServerMsg::Status(st) = handle_control(ClientMsg::Status, &services, &registry) else {
            panic!("expected Status");
        };
        assert!(!st.index.contains("re-embedding"), "{}", st.index);
        let kg = crate::kg_cmd::search_out(&services.index, "load_user", None, 5, false);
        assert!(kg.notes.is_empty(), "{:?}", kg.notes);
        let _ = (std::fs::remove_dir_all(a), std::fs::remove_dir_all(b));
    }

    /// `kludge server status` names the in-process LLM's state on its own
    /// line (carried in `index`, the wire unchanged): the process's model
    /// slot as `local::status_line` reads it. (The slot is process-wide and
    /// the slm eval test drafts through it, so the state itself is not
    /// asserted here; `local::tests::the_status_line_names_the_state` holds
    /// the wording.)
    #[test]
    fn status_reports_llm_residency() {
        let services = test_services();
        let registry = Arc::new(Registry::new());
        let ServerMsg::Status(st) = handle_control(ClientMsg::Status, &services, &registry) else {
            panic!("expected Status");
        };
        let llm: Vec<&str> = st.index.lines().filter(|l| l.starts_with("llm: ")).collect();
        assert_eq!(llm.len(), 1, "{:?}", st.index);
        #[cfg(not(feature = "bundled-llm"))]
        assert_eq!(llm, ["llm: not in this build"], "{:?}", st.index);
        #[cfg(feature = "bundled-llm")]
        assert!(
            ["llm: not loaded", "llm: loading"].contains(&llm[0]) || llm[0].contains(" resident ("),
            "{llm:?}"
        );
        assert!(kludge_agents::local::settings().is_some(), "Services configured [router.local]");
        assert_eq!(status_tail("", "llm: x"), "llm: x");
        assert_eq!(status_tail("index: y", "llm: x"), "index: y\nllm: x");
        // No `[[chat.help_docs]]` (the test config): no help-docs line.
        assert!(!st.index.contains("help docs"), "{:?}", st.index);
    }

    /// With `[[chat.help_docs]]` configured, `kludge server status` has a
    /// `help docs:` line: `not read yet` before a retrieved turn read the
    /// files, then the counts.
    #[test]
    fn status_names_the_help_docs() {
        let dir = crate::search::test_dir("status-help-docs");
        std::fs::write(dir.join("README.md"), "# Ply\n\nPanes split.\n").unwrap();
        // The tools come from the config (the chat pane hands them to the
        // slot); the hash embedder keeps the index off the network.
        let mut config = kludge_config::Config::default();
        config.chat.help_docs = vec![kludge_config::HelpDocs {
            name: "ply".into(),
            about: String::new(),
            docs: vec![
                dir.join("README.md").display().to_string(),
                dir.join("GONE.md").display().to_string(),
            ],
        }];
        let services = crate::app::test_support::test_services_with_help(
            config,
            Arc::new(kludge_kg::HashEmbedder),
        );
        let registry = Arc::new(Registry::new());
        let status = || {
            let ServerMsg::Status(st) = handle_control(ClientMsg::Status, &services, &registry)
            else {
                panic!("expected Status");
            };
            st.index
        };
        let before = status();
        assert!(
            before.lines().any(|l| l == "help docs: not read yet"),
            "{before:?}"
        );
        services.help.index();
        let after = status();
        assert!(
            after
                .lines()
                .any(|l| l == "help docs: ply 1 file (1 missing)"),
            "{after:?}"
        );
        assert!(after.lines().any(|l| l.starts_with("llm: ")), "{after:?}");
        assert_eq!(help_status("llm: x", None), "llm: x");
        assert_eq!(
            help_status("llm: x", Some("help docs: y")),
            "llm: x\nhelp docs: y"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
