use std::collections::HashMap;
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use pyre_mux::{PaneTree, Rect, leaves, to_wire};
use pyre_protocol::{LayoutSnapshot, PaneId, SplitDir};
use tokio::sync::{Mutex, broadcast};

use crate::storage::Storage;

const SESSION_EVENT_CAPACITY: usize = 1024;

#[derive(Debug, Clone)]
pub enum SessionEvent {
    Output(PaneId, Vec<u8>),
    Layout(LayoutSnapshot),
    PaneExit(PaneId, Option<i32>),
}

pub struct Pane {
    #[allow(dead_code)]
    pub id: PaneId,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    master: Arc<Mutex<Box<dyn MasterPty + Send>>>,
    child: Arc<std::sync::Mutex<Option<Box<dyn portable_pty::Child + Send + Sync>>>>,
    /// The daemon's own view of the pane's screen, fed from the PTY
    /// reader. On attach (or when a client falls behind) we send
    /// `term.dump_state()` — a clean re-render — instead of raw output
    /// bytes, so a client never starts mid-escape-sequence.
    pub term: Arc<std::sync::Mutex<pyre_term::Term>>,
}

impl Pane {
    pub fn spawn(
        id: PaneId,
        rows: u16,
        cols: u16,
        events_tx: broadcast::Sender<SessionEvent>,
    ) -> Result<Self> {
        Self::spawn_with(id, rows, cols, events_tx, None, &[], None)
    }

    /// `Pane::spawn` in a specific directory (falls back to `$HOME` if
    /// the path no longer exists).
    pub fn spawn_in(
        id: PaneId,
        rows: u16,
        cols: u16,
        events_tx: broadcast::Sender<SessionEvent>,
        cwd: Option<std::path::PathBuf>,
    ) -> Result<Self> {
        Self::spawn_with(id, rows, cols, events_tx, None, &[], cwd)
    }

    /// `Pane::spawn` variant that takes an optional `argv` override and
    /// extra env vars. Used by the AI sidecar feature to launch
    /// `pyre-ai` instead of `$SHELL` without forking the entire spawn
    /// path.
    pub fn spawn_with(
        id: PaneId,
        rows: u16,
        cols: u16,
        events_tx: broadcast::Sender<SessionEvent>,
        argv_override: Option<Vec<String>>,
        extra_env: &[(String, String)],
        cwd: Option<std::path::PathBuf>,
    ) -> Result<Self> {
        // `[shell]` from ~/.pyre/config.toml. Re-read per spawn so a config
        // edit applies to the next pane without bouncing the daemon.
        let cfg = pyre_config::load(&pyre_config::default_path());
        let pty = native_pty_system();
        let pair = pty
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .context("openpty failed")?;

        let shell = cfg
            .shell
            .program
            .clone()
            .or_else(|| std::env::var("SHELL").ok())
            .unwrap_or_else(|| "/bin/sh".into());
        let shell_name = std::path::Path::new(&shell)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("");
        let use_override = argv_override.is_some();
        // On Apple Silicon, wrap the spawn in `/usr/bin/arch -arm64`. Why:
        // portable-pty uses Rust's std::process::Command (fork+exec) and
        // doesn't call `posix_spawnattr_setbinpref_np`, so when it execs
        // a universal binary that has `arm64e + x86_64` slices but no
        // plain `arm64` slice (notably `/bin/zsh` and `/bin/bash`),
        // dyld picks x86_64 → Rosetta — which then breaks `brew install`
        // (homebrew refuses x86_64 callers from its arm64 prefix) and
        // any other tool that sniffs the running arch. Prepending
        // `arch -arm64` forces an arm64-class child explicitly. The
        // override path (used by pyre-ai etc.) doesn't need this — those
        // are pyre binaries already known to be arm64.
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        let arch_prefix: &[&str] = &["/usr/bin/arch", "-arm64"];
        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        let arch_prefix: &[&str] = &[];

        let mut cmd = match argv_override {
            Some(argv) if !argv.is_empty() => {
                let mut c = CommandBuilder::new(&argv[0]);
                for a in &argv[1..] {
                    c.arg(a);
                }
                c
            }
            _ if !arch_prefix.is_empty() => {
                let mut c = CommandBuilder::new(arch_prefix[0]);
                for a in &arch_prefix[1..] {
                    c.arg(a);
                }
                c.arg(&shell);
                c
            }
            _ => CommandBuilder::new(&shell),
        };
        // Login shell: on by default on macOS so `/etc/zprofile` runs
        // `path_helper` and PATH matches Terminal.app / Ghostty. `[shell]
        // login = false` opts out; `PYRE_LOGIN_SHELL=1` forces it on.
        if !use_override && (cfg.shell.login || std::env::var("PYRE_LOGIN_SHELL").is_ok()) {
            cmd.arg("-l");
        }
        // Diagnostic escape hatch: skip every rc file. Useful for isolating
        // rendering bugs in heavy prompts (powerlevel10k etc.) from the
        // terminal emulator itself.
        if !use_override && std::env::var("PYRE_NO_RC").is_ok() {
            match shell_name {
                "zsh" => {
                    cmd.arg("--no-rcs");
                    cmd.arg("--no-globalrcs");
                }
                "bash" => {
                    cmd.arg("--noprofile");
                    cmd.arg("--norc");
                }
                "fish" => {
                    cmd.arg("--no-config");
                }
                _ => {}
            }
        }
        // Start where the user expects: the directory the split came from
        // or the saved one on restore, never wherever pyred was launched.
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        let start_dir = cwd
            .filter(|p| p.is_dir())
            .or(home)
            .unwrap_or_else(|| std::path::PathBuf::from("/"));
        cmd.cwd(start_dir);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        // Let user shells / prompt frameworks detect that they're running
        // inside pyre — useful for conditionally hiding prompt segments.
        cmd.env("PYRE", "1");
        // Most image-preview / TUI tools env-sniff `TERM_PROGRAM` to decide
        // whether to use the Kitty graphics protocol. Pyre's implementation
        // is feature-complete (transmit + a=p / a=d / a=q / cell coverage /
        // X+Y offsets / LRU), so we advertise as a known supporter. Ghostty
        // is the closest match behaviour-wise — its graphics support is
        // Kitty-spec, it's not as widely fingerprinted as Kitty itself
        // (which some tools probe for kitten-specific features we don't
        // have), and we already share its dracula-ish defaults. Tools that
        // truly need to know it's pyre check `PYRE=1` which we still set.
        // `KITTY_WINDOW_ID` is the other common env-sniff target — present
        // on any Kitty-spec terminal — so we set it too.
        //
        // The masquerade can be turned off via `PYRE_TERM_PROGRAM=pyre`
        // (or any other value). Useful when a shell rc has a Ghostty
        // integration block that conflicts with pyre — drop back to
        // `pyre` to keep the env clean at the cost of image-preview
        // tools needing manual configuration.
        let term_program = std::env::var("PYRE_TERM_PROGRAM").unwrap_or_else(|_| "ghostty".into());
        cmd.env("TERM_PROGRAM", &term_program);
        cmd.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
        if term_program == "ghostty" || std::env::var("PYRE_KITTY_HINT").is_ok() {
            cmd.env("KITTY_WINDOW_ID", "pyre");
        }
        // Strip a few env vars that bleed in from whichever terminal launched
        // pyre, so the child shell starts close to a clean macOS Terminal.app
        // / iTerm baseline. These specifically trigger node-version prompt
        // segments to render unnecessarily.
        for v in [
            "NVM_DIR",
            "NVM_BIN",
            "NVM_INC",
            "NVM_CD_FLAGS",
            "NVM_RC_VERSION",
            "NODE_VERSION",
            "NODENV_VERSION",
            "NODENV_ROOT",
            "NODENV_SHELL",
            "NODENV_HOOK_PATH",
            "PNPM_HOME",
            "PYENV_VERSION",
            "PYENV_SHELL",
            "RBENV_VERSION",
            "RBENV_SHELL",
            "GOENV_VERSION",
        ] {
            // CommandBuilder inherits the parent env; explicitly unset.
            cmd.env_remove(v);
        }
        // Caller-supplied env (used by the AI sidecar to pass
        // `PYRE_AI_PROVIDER` / `PYRE_AI_SEED` to `pyre-ai`).
        for (k, v) in extra_env {
            cmd.env(k, v);
        }

        let child = pair.slave.spawn_command(cmd).context("spawn shell")?;
        drop(pair.slave);

        let writer = pair.master.take_writer().context("take writer")?;
        let mut reader = pair.master.try_clone_reader().context("clone reader")?;

        let term = Arc::new(std::sync::Mutex::new(pyre_term::Term::new(rows, cols)));
        let child_slot = Arc::new(std::sync::Mutex::new(Some(child)));

        // PTY reader: blocking thread (portable-pty is sync). Feeds the
        // daemon-side terminal and publishes Output. When the reader EOFs,
        // it waits on the child and publishes PaneExit.
        {
            let events_tx = events_tx.clone();
            let term = term.clone();
            let child_slot = child_slot.clone();
            std::thread::Builder::new()
                .name(format!("pyred-pty-reader-{}", id.0))
                .spawn(move || {
                    // 32 KiB reads; when a read comes back full there is
                    // almost certainly more queued (a `cat`, a build log), so
                    // keep reading up to the coalesce cap before publishing —
                    // one frame on the socket instead of dozens. A short read
                    // (an echoed keystroke, a prompt) publishes immediately,
                    // so interactive latency is untouched.
                    const READ_BUF: usize = 32 * 1024;
                    const COALESCE_CAP: usize = 256 * 1024;
                    let mut buf = vec![0u8; READ_BUF];
                    loop {
                        match std::io::Read::read(&mut reader, &mut buf) {
                            Ok(0) => break,
                            Ok(n) => {
                                let mut chunk = buf[..n].to_vec();
                                let mut last = n;
                                while last == READ_BUF && chunk.len() < COALESCE_CAP {
                                    match std::io::Read::read(&mut reader, &mut buf) {
                                        Ok(0) => break,
                                        Ok(m) => {
                                            chunk.extend_from_slice(&buf[..m]);
                                            last = m;
                                        }
                                        Err(_) => break,
                                    }
                                }
                                if let Ok(mut t) = term.lock() {
                                    t.feed(&chunk);
                                    // The client's parser answers queries
                                    // and renders images; ours just keeps
                                    // state, so drop those side channels.
                                    let _ = t.take_responses();
                                    let _ = t.drain_kitty_images();
                                }
                                let _ = events_tx.send(SessionEvent::Output(id, chunk));
                            }
                            Err(_) => break,
                        }
                    }
                    // Reader closed — reap the child and announce.
                    let mut taken = None;
                    if let Ok(mut guard) = child_slot.lock() {
                        taken = guard.take();
                    }
                    let status = match taken {
                        Some(mut c) => c.wait().ok().map(|s| s.exit_code() as i32),
                        None => None,
                    };
                    let _ = events_tx.send(SessionEvent::PaneExit(id, status));
                })
                .context("spawn pty reader thread")?;
        }

        Ok(Self {
            id,
            writer: Arc::new(Mutex::new(writer)),
            master: Arc::new(Mutex::new(pair.master)),
            child: child_slot,
            term,
        })
    }

    /// Working directory of the pane's foreground process (the shell, or
    /// whatever it is running). Best-effort: `None` if the PTY is gone
    /// or the OS won't tell us.
    pub fn cwd(&self) -> Option<std::path::PathBuf> {
        let master = self.master.try_lock().ok()?;
        let fd = master.as_raw_fd()?;
        // Foreground process group of the terminal, falling back to the
        // child we spawned. The group leader's pid is the group id.
        let fg = unsafe { libc::tcgetpgrp(fd) };
        let pid = if fg > 0 {
            fg
        } else {
            master.process_group_leader()?
        };
        drop(master);
        proc_cwd(pid)
    }

    pub async fn write_input(&self, bytes: &[u8]) -> std::io::Result<()> {
        let mut w = self.writer.lock().await;
        // The PTY writer is a plain blocking fd. If the child has stopped
        // draining its input the write blocks; keep that off the async
        // worker so other panes keep flowing.
        tokio::task::block_in_place(|| {
            w.write_all(bytes)?;
            w.flush()
        })
    }

    /// The reader thread has already reaped the child (EOF on the PTY).
    pub fn has_exited(&self) -> bool {
        self.child
            .lock()
            .map(|slot| slot.is_none())
            .unwrap_or(false)
    }

    pub async fn resize(&self, rows: u16, cols: u16) {
        if let Ok(mut t) = self.term.lock() {
            t.resize(rows, cols);
        }
        let m = self.master.lock().await;
        let _ = m.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
    }

    pub fn kill(&self) {
        if let Ok(mut guard) = self.child.lock()
            && let Some(c) = guard.as_mut()
        {
            let _ = c.kill();
        }
    }
}

pub struct Session {
    #[allow(dead_code)]
    pub name: String,
    pub tree: PaneTree,
    pub panes: HashMap<PaneId, Arc<Pane>>,
    pub focused: PaneId,
    pub cols: u16,
    pub rows: u16,
    pub events_tx: broadcast::Sender<SessionEvent>,
    /// User-set labels per pane (empty entries means "no override").
    pub pane_names: HashMap<PaneId, String>,
}

impl Session {
    pub fn rect(&self) -> Rect {
        Rect::new(0, 0, self.cols, self.rows)
    }

    pub fn snapshot(&self) -> LayoutSnapshot {
        // Strip empty labels so the client doesn't paint blank names.
        let pane_names = self
            .pane_names
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| (*k, v.clone()))
            .collect();
        let cwds = self
            .panes
            .iter()
            .filter_map(|(id, p)| p.cwd().map(|c| (*id, c.to_string_lossy().into_owned())))
            .collect();
        LayoutSnapshot {
            tree: to_wire(&self.tree),
            focused: self.focused,
            cols: self.cols,
            rows: self.rows,
            pane_names,
            cwds,
        }
    }

    pub async fn apply_layout(&self) {
        let layout = self.tree.layout(self.rect());
        for (pane_id, r) in layout {
            if let Some(p) = self.panes.get(&pane_id) {
                p.resize(r.h.max(1), r.w.max(1)).await;
            }
        }
    }

    /// A clean re-render of every pane's screen, for a client that is
    /// attaching or resyncing.
    pub fn screen_dumps(&self) -> Vec<(PaneId, Vec<u8>)> {
        self.panes
            .iter()
            .filter_map(|(id, p)| p.term.lock().ok().map(|t| (*id, t.dump_state())))
            .collect()
    }
}

pub struct Mux {
    sessions: HashMap<String, Arc<Mutex<Session>>>,
    next_pane: AtomicU64,
    storage: Arc<Storage>,
}

impl Mux {
    pub fn new(storage: Arc<Storage>) -> Self {
        Self {
            sessions: HashMap::new(),
            next_pane: AtomicU64::new(0),
            storage,
        }
    }

    pub fn alloc_pane_id(&self) -> PaneId {
        PaneId(self.next_pane.fetch_add(1, Ordering::SeqCst))
    }

    pub fn storage(&self) -> Arc<Storage> {
        self.storage.clone()
    }

    pub fn get_or_create(
        &mut self,
        name: &str,
        rows: u16,
        cols: u16,
    ) -> Result<Arc<Mutex<Session>>> {
        if let Some(s) = self.sessions.get(name) {
            return Ok(s.clone());
        }

        let (events_tx, _) = broadcast::channel::<SessionEvent>(SESSION_EVENT_CAPACITY);
        let saved = self.storage.load_layout(name).ok().flatten();

        let session = if let Some(saved) = saved {
            self.recreate_from_saved(name, &saved, rows, cols, events_tx.clone())?
        } else {
            self.create_fresh(name, rows, cols, events_tx.clone())?
        };

        // Persist the initial layout so a daemon restart can find this session.
        persist(&self.storage, &session);

        let arc = Arc::new(Mutex::new(session));
        self.sessions.insert(name.to_string(), arc.clone());

        // Supervisor: listens for PaneExit and closes the pane in the tree.
        let supervisor_arc = arc.clone();
        let storage = self.storage.clone();
        tokio::spawn(supervisor(supervisor_arc, storage));

        // Periodic scrollback flush so reattach after a daemon crash sees recent
        // output, not just state from the last layout mutation.
        let flush_arc = arc.clone();
        let flush_storage = self.storage.clone();
        tokio::spawn(periodic_flush(flush_arc, flush_storage));

        Ok(arc)
    }

    fn create_fresh(
        &self,
        name: &str,
        rows: u16,
        cols: u16,
        events_tx: broadcast::Sender<SessionEvent>,
    ) -> Result<Session> {
        let pane_id = self.alloc_pane_id();
        let pane = Pane::spawn(pane_id, rows, cols, events_tx.clone())?;
        let mut panes = HashMap::new();
        panes.insert(pane_id, Arc::new(pane));
        Ok(Session {
            name: name.to_string(),
            tree: PaneTree::single(pane_id),
            panes,
            focused: pane_id,
            cols,
            rows,
            events_tx,
            pane_names: HashMap::new(),
        })
    }

    fn recreate_from_saved(
        &self,
        name: &str,
        saved: &LayoutSnapshot,
        rows: u16,
        cols: u16,
        events_tx: broadcast::Sender<SessionEvent>,
    ) -> Result<Session> {
        let saved_tree = pyre_mux::from_wire(&saved.tree);
        let saved_leaves = leaves(&saved_tree);
        // Restored panes get a fresh shell in their saved directory — no
        // replay of old output. Clean prompt, right place, nothing stale.
        let mut mapping: HashMap<PaneId, PaneId> = HashMap::new();
        let mut panes: HashMap<PaneId, Arc<Pane>> = HashMap::new();
        for old_id in &saved_leaves {
            let new_id = self.alloc_pane_id();
            mapping.insert(*old_id, new_id);
            let cwd = saved.cwds.get(old_id).map(std::path::PathBuf::from);
            let pane = Pane::spawn_in(new_id, rows, cols, events_tx.clone(), cwd)?;
            panes.insert(new_id, Arc::new(pane));
        }
        let new_tree = remap_tree(&saved_tree, &mapping);
        let focused = mapping
            .get(&saved.focused)
            .copied()
            .unwrap_or_else(|| *panes.keys().next().unwrap());
        // Carry forward any pane labels saved with the layout (remapped to
        // the freshly-spawned pane IDs).
        let pane_names = saved
            .pane_names
            .iter()
            .filter_map(|(old, name)| mapping.get(old).map(|new| (*new, name.clone())))
            .collect();
        Ok(Session {
            name: name.to_string(),
            tree: new_tree,
            panes,
            focused,
            cols,
            rows,
            events_tx,
            pane_names,
        })
    }

    #[allow(dead_code)]
    pub fn list_in_memory(&self) -> Vec<String> {
        self.sessions.keys().cloned().collect()
    }

    /// Snapshot of `(name, Arc<Mutex<Session>>)` for every in-memory session.
    /// Each handle is independently lockable, so the caller can drop the mux
    /// lock and then walk each session in turn.
    /// Write every session's layout + replay to disk. Used right before
    /// the daemon exits on purpose (version mismatch) so the client that
    /// spawns the replacement finds everything where it was.
    pub async fn persist_all(&self) {
        for (_, s) in self.snapshot_handles() {
            let s = s.lock().await;
            persist(&self.storage, &s);
        }
    }

    pub fn snapshot_handles(&self) -> Vec<(String, Arc<Mutex<Session>>)> {
        self.sessions
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// Rename a session both in-memory and in storage. Returns:
    ///   - `Ok(true)` if the rename happened
    ///   - `Err` if `new` already exists OR `old` doesn't exist anywhere
    pub async fn rename(&mut self, old: &str, new: &str) -> Result<bool> {
        if new.is_empty() {
            anyhow::bail!("new name cannot be empty");
        }
        if old == new {
            return Ok(false);
        }
        if self.sessions.contains_key(new) {
            anyhow::bail!("a session named {new:?} is already running");
        }
        // Disk side first — preserves layout/replays even if no one is attached.
        let on_disk = self.storage.rename_session(old, new)?;
        let in_mem_arc = self.sessions.remove(old);
        if let Some(arc) = in_mem_arc.as_ref() {
            {
                let mut s = arc.lock().await;
                s.name = new.to_string();
            }
            self.sessions.insert(new.to_string(), arc.clone());
        }
        let in_mem = in_mem_arc.is_some();
        if !in_mem && !on_disk {
            anyhow::bail!("no session named {old:?}");
        }
        // Persist the renamed in-memory session immediately. If it was
        // never flushed before the rename (rename_session would have
        // returned `false`), this is the first time it lands on disk.
        // Either way, we don't want to depend on the 2s periodic flush
        // surviving a kill window.
        if let Some(arc) = in_mem_arc.as_ref() {
            let s = arc.lock().await;
            if let Err(e) = self.storage.save_layout(new, &s.snapshot()) {
                tracing::warn!(error = ?e, "save session rename");
            }
        }
        Ok(true)
    }

    /// Delete a session both in-memory and on disk. Kills any live shells
    /// belonging to its panes. Returns:
    ///   - `Ok(true)` if the session existed in memory or on disk and was
    ///     removed
    ///   - `Ok(false)` if no session by that name existed anywhere
    ///   - `Err` if the on-disk delete failed (in-memory removal still happens)
    pub async fn delete(&mut self, name: &str) -> Result<bool> {
        let in_mem_arc = self.sessions.remove(name);
        // Kill the shells so PTYs close cleanly. Drop the Session afterwards.
        if let Some(arc) = in_mem_arc.as_ref() {
            let sess = arc.lock().await;
            for pane in sess.panes.values() {
                pane.kill();
            }
        }
        let in_mem = in_mem_arc.is_some();
        let on_disk = self.storage.load_layout(name).ok().flatten().is_some();
        if on_disk {
            self.storage.delete_session(name)?;
        }
        Ok(in_mem || on_disk)
    }

    /// Drop every in-memory session (killing all shells) and wipe the
    /// on-disk layouts + replay buffers. Returns the set of names
    /// we destroyed so the connection layer can decide what to do
    /// for the still-attached client.
    pub async fn clear_all(&mut self) -> Result<Vec<String>> {
        let names: Vec<String> = self.sessions.keys().cloned().collect();
        for arc in self.sessions.values() {
            let sess = arc.lock().await;
            for pane in sess.panes.values() {
                pane.kill();
            }
        }
        self.sessions.clear();
        self.storage.clear_all_sessions()?;
        Ok(names)
    }
}

fn remap_tree(tree: &PaneTree, mapping: &HashMap<PaneId, PaneId>) -> PaneTree {
    match tree {
        PaneTree::Leaf(id) => PaneTree::Leaf(*mapping.get(id).unwrap_or(id)),
        PaneTree::Split { dir, ratio, a, b } => PaneTree::Split {
            dir: *dir,
            ratio: *ratio,
            a: Box::new(remap_tree(a, mapping)),
            b: Box::new(remap_tree(b, mapping)),
        },
    }
}

/// Save the current snapshot + replay buffers to storage. Logs (doesn't fail)
/// on errors so the daemon stays up if disk is misbehaving.
/// Current working directory of `pid`.
#[cfg(target_os = "macos")]
fn proc_cwd(pid: libc::pid_t) -> Option<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
    let n = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            &mut info as *mut _ as *mut libc::c_void,
            size,
        )
    };
    if n <= 0 {
        return None;
    }
    // `vip_path` is `[[c_char; 32]; 32]` = one MAXPATHLEN NUL-terminated
    // buffer split for libc's MSRV; treat it as flat bytes.
    let raw: &[u8] = unsafe {
        std::slice::from_raw_parts(
            info.pvi_cdir.vip_path.as_ptr() as *const u8,
            std::mem::size_of_val(&info.pvi_cdir.vip_path),
        )
    };
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    if end == 0 {
        return None;
    }
    Some(std::path::PathBuf::from(std::ffi::OsStr::from_bytes(
        &raw[..end],
    )))
}

#[cfg(target_os = "linux")]
fn proc_cwd(pid: libc::pid_t) -> Option<std::path::PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn proc_cwd(_pid: libc::pid_t) -> Option<std::path::PathBuf> {
    None
}

fn persist(storage: &Storage, session: &Session) {
    if let Err(e) = storage.save_layout(&session.name, &session.snapshot()) {
        tracing::warn!(error = ?e, name = %session.name, "save layout failed");
    }
}

/// Re-save the layout every few seconds if anything in it moved — the
/// pane cwds change as the user `cd`s around and there's no event for
/// that. Skipped when the snapshot is byte-identical so idle sessions
/// cost nothing on disk.
async fn periodic_flush(session: Arc<Mutex<Session>>, storage: Arc<Storage>) {
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(5));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut last: Vec<u8> = Vec::new();
    loop {
        tick.tick().await;
        let (name, snap) = {
            let s = session.lock().await;
            (s.name.clone(), s.snapshot())
        };
        let Ok(bytes) = postcard::to_allocvec(&snap) else {
            continue;
        };
        if bytes == last {
            continue;
        }
        if let Err(e) = storage.save_layout(&name, &snap) {
            tracing::warn!(error = ?e, %name, "periodic save_layout failed");
        } else {
            last = bytes;
        }
    }
}

async fn supervisor(session_arc: Arc<Mutex<Session>>, storage: Arc<Storage>) {
    let mut rx = {
        let s = session_arc.lock().await;
        s.events_tx.subscribe()
    };
    loop {
        match rx.recv().await {
            Ok(SessionEvent::PaneExit(id, _)) => {
                let mut s = session_arc.lock().await;
                if !s.tree.close(id) {
                    // Last pane exited; session is empty. Leave in storage so
                    // the user can re-attach and get a fresh shell.
                    continue;
                }
                s.panes.remove(&id);
                if s.focused == id {
                    s.focused = leaves(&s.tree).first().copied().unwrap_or(id);
                }
                s.apply_layout().await;
                let snap = s.snapshot();
                // Disk first: a client may act on the Layout (or the daemon may
                // die) before the commit otherwise.
                persist(&storage, &s);
                let _ = s.events_tx.send(SessionEvent::Layout(snap));
            }
            Ok(_) => {}
            Err(broadcast::error::RecvError::Closed) => break,
            Err(broadcast::error::RecvError::Lagged(_)) => {
                // We may have missed a PaneExit. Anything whose child has
                // already been reaped but is still in the tree is dead;
                // close it now rather than leave a zombie pane forever.
                let mut s = session_arc.lock().await;
                let dead: Vec<PaneId> = s
                    .panes
                    .iter()
                    .filter(|(_, p)| p.has_exited())
                    .map(|(id, _)| *id)
                    .collect();
                let mut changed = false;
                for id in dead {
                    if s.tree.close(id) {
                        s.panes.remove(&id);
                        if s.focused == id {
                            s.focused = leaves(&s.tree).first().copied().unwrap_or(id);
                        }
                        changed = true;
                    }
                }
                if changed {
                    s.apply_layout().await;
                    let snap = s.snapshot();
                    // Disk first: a client may act on the Layout (or the daemon may
                    // die) before the commit otherwise.
                    persist(&storage, &s);
                    let _ = s.events_tx.send(SessionEvent::Layout(snap));
                }
            }
        }
    }
}

pub async fn split_pane(
    mux: &Arc<Mutex<Mux>>,
    session: &Arc<Mutex<Session>>,
    from: PaneId,
    dir: SplitDir,
    cmd: Option<Vec<String>>,
    env: Vec<(String, String)>,
) -> Result<PaneId> {
    let (new_id, storage) = {
        let m = mux.lock().await;
        (m.alloc_pane_id(), m.storage())
    };
    let events_tx = {
        let s = session.lock().await;
        s.events_tx.clone()
    };
    let (rows, cols, cwd) = {
        let s = session.lock().await;
        let cwd = s.panes.get(&from).and_then(|p| p.cwd());
        (s.rows, s.cols, cwd)
    };
    let pane = Pane::spawn_with(new_id, rows, cols, events_tx, cmd, &env, cwd)?;
    let mut s = session.lock().await;
    if !s.tree.split(from, new_id, dir) {
        anyhow::bail!("split: pane {from} not found");
    }
    s.panes.insert(new_id, Arc::new(pane));
    s.focused = new_id;
    s.apply_layout().await;
    let snap = s.snapshot();
    // Disk first: a client may act on the Layout (or the daemon may
    // die) before the commit otherwise.
    persist(&storage, &s);
    let _ = s.events_tx.send(SessionEvent::Layout(snap));
    Ok(new_id)
}

pub async fn close_pane(
    session: &Arc<Mutex<Session>>,
    storage: &Arc<Storage>,
    pane: PaneId,
) -> Result<()> {
    let kill_target = {
        let s = session.lock().await;
        s.panes.get(&pane).cloned()
    };
    // Killing the child triggers the reader to EOF; the supervisor handles
    // tree-close + layout broadcast on the resulting PaneExit. We don't mutate
    // the tree here, so requests are idempotent.
    if let Some(p) = kill_target {
        p.kill();
    } else {
        tracing::debug!(?pane, "close: pane not found");
    }
    let _ = storage;
    Ok(())
}

pub async fn focus_pane(session: &Arc<Mutex<Session>>, pane: PaneId) -> Result<()> {
    let mut s = session.lock().await;
    if s.panes.contains_key(&pane) {
        s.focused = pane;
        let snap = s.snapshot();
        let _ = s.events_tx.send(SessionEvent::Layout(snap));
    }
    Ok(())
}

pub async fn focus_move(
    session: &Arc<Mutex<Session>>,
    dir: pyre_protocol::FocusMove,
) -> Result<()> {
    let mut s = session.lock().await;
    let mux_dir = match dir {
        pyre_protocol::FocusMove::Left => pyre_mux::FocusDir::Left,
        pyre_protocol::FocusMove::Right => pyre_mux::FocusDir::Right,
        pyre_protocol::FocusMove::Up => pyre_mux::FocusDir::Up,
        pyre_protocol::FocusMove::Down => pyre_mux::FocusDir::Down,
    };
    if let Some(next) = pyre_mux::neighbor(&s.tree, s.focused, mux_dir, s.rect()) {
        s.focused = next;
        let snap = s.snapshot();
        let _ = s.events_tx.send(SessionEvent::Layout(snap));
    }
    Ok(())
}

pub async fn resize_split(
    session: &Arc<Mutex<Session>>,
    storage: &Arc<Storage>,
    pane: PaneId,
    dir: SplitDir,
    delta: f32,
) -> Result<()> {
    let mut s = session.lock().await;
    if s.tree.resize(pane, dir, delta) {
        s.apply_layout().await;
        let snap = s.snapshot();
        let _ = s.events_tx.send(SessionEvent::Layout(snap));
        persist(storage, &s);
    }
    Ok(())
}

pub async fn resize_window(
    session: &Arc<Mutex<Session>>,
    storage: &Arc<Storage>,
    cols: u16,
    rows: u16,
) -> Result<()> {
    let mut s = session.lock().await;
    s.cols = cols;
    s.rows = rows;
    s.apply_layout().await;
    let snap = s.snapshot();
    let _ = s.events_tx.send(SessionEvent::Layout(snap));
    persist(storage, &s);
    Ok(())
}
