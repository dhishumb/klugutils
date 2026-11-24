//! One password per `klug update` (docs/plans/klug-one-password.md).
//!
//! macOS keeps a partition list on every Keychain item: a rebuilt binary
//! has a new `cdhash:`, so macOS asks before it may read the item, once
//! per item per build. klug asks the Mac login password once per run, at
//! the terminal, and serves a private Unix socket while the installers
//! run. Each installer calls `"${KLUG_GRANT:-:}" <path>` after it signs a
//! build; klug checks that the path is the product's, that the build is
//! signed with klugutils-codesign, and adds the build's cdhash to each of
//! the product's items whose access list already trusts the build. An item
//! whose list trusts only an older certificate is left alone and reported:
//! it needs one Always Allow, once.
//!
//! The password never leaves klug except on `security -i`'s stdin; it is
//! wiped when the run ends. A grant never fails an install.

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use zeroize::Zeroizing;

use crate::Ctx;
use crate::keychain::{self, Code, Item, Keychain, Kind, SecurityLine, Wanted};
use crate::layout;
use crate::manifest::{Manifest, Tenant};
use crate::registry::Registry;
use crate::util::{Result, tilde};

/// What klug asks, once per run.
pub const PROMPT: &str = "Mac login password (once: lets the new builds use their Keychain keys): ";

/// What `klug identity create` asks when codesign's key needs it.
pub const KEY_PROMPT: &str =
    "Mac login password (once: lets codesign use the klugutils-codesign key without asking): ";

/// The installers' hook: `"${KLUG_GRANT:-:}" <path>`.
pub const ENV_GRANT: &str = "KLUG_GRANT";
/// The socket `klug grant` talks to.
pub const ENV_SOCK: &str = "KLUG_GRANT_SOCK";
/// The name klug answers to as the hook: a link to klug in the socket's
/// folder, so `"$KLUG_GRANT"` is one word even when klug's path has spaces.
pub const LINK_NAME: &str = "klug-grant";

/// The partition list codesign's key needs so codesign may use it with no
/// dialog (Design 7).
const CODESIGN_PARTITIONS: [&str; 3] = ["apple-tool:", "apple:", "codesign:"];

fn w(e: std::io::Error) -> String {
    e.to_string()
}

// ------------------------------------------------------------ the password

/// Whether this run asks the password: macOS, not a scratch run, a person
/// at the terminal, and at least one of `tenants` keeps Keychain items.
pub fn wanted(ctx: &Ctx, m: &Manifest, tenants: &[String]) -> bool {
    cfg!(target_os = "macos")
        && ctx.os == "macos"
        && !layout::scratch(ctx)
        && ctx.answers.terminal()
        && tenants
            .iter()
            .any(|n| m.get(n).is_ok_and(Tenant::has_keychain_items))
}

/// Asks `prompt` (not echoed) until `check` takes the answer, three tries.
/// Enter on the empty line, the end of input, three wrong answers or a
/// failed check all mean None: the run goes on as before, with dialogs.
pub fn ask_password(
    ctx: &Ctx,
    out: &mut dyn Write,
    prompt: &str,
    check: &dyn Fn(&str) -> Result<bool>,
) -> Option<Zeroizing<String>> {
    let as_before = "the Keychain may ask for each new build, as before";
    for left in (0..3).rev() {
        let Some(pw) = ctx.ask_secret(out, prompt) else {
            let _ = writeln!(out, "  keychain: no answer; {as_before}");
            return None;
        };
        if pw.is_empty() {
            let _ = writeln!(out, "  keychain: skipped; {as_before}");
            return None;
        }
        match check(&pw) {
            Ok(true) => return Some(pw),
            Ok(false) if left > 0 => {
                let _ = writeln!(
                    out,
                    "  that is not your login password ({left} more {})",
                    if left == 1 { "try" } else { "tries" }
                );
            }
            Ok(false) => {}
            Err(e) => {
                let _ = writeln!(out, "  keychain: could not check it ({e}); {as_before}");
                return None;
            }
        }
    }
    let _ = writeln!(out, "  keychain: three wrong passwords; {as_before}");
    None
}

/// The login password, checked against the login keychain, for one run.
pub struct Password {
    pw: Zeroizing<String>,
    keychain: PathBuf,
}

impl Password {
    /// Asks it when [`wanted`]; None when not asked or skipped.
    pub fn ask(ctx: &Ctx, out: &mut dyn Write, m: &Manifest, tenants: &[String]) -> Option<Self> {
        if !wanted(ctx, m, tenants) {
            return None;
        }
        let path = match keychain::login_keychain() {
            Ok(p) => p,
            Err(e) => {
                let _ = writeln!(out, "  keychain: {e}; no grants");
                return None;
            }
        };
        let kc = match Keychain::open(&path) {
            Ok(k) => k,
            Err(e) => {
                let _ = writeln!(out, "  keychain: {e}; no grants");
                return None;
            }
        };
        let pw = ask_password(ctx, out, PROMPT, &|p| kc.check_password(p))?;
        Some(Password { pw, keychain: path })
    }

    /// Starts the grant service for a run: the identity's SHA-1, codesign's
    /// key (Design 7), the socket. None (and a note) when something is
    /// missing: the run goes on without grants.
    pub fn start(
        self,
        ctx: &Ctx,
        out: &mut dyn Write,
        m: &Manifest,
        reg: &Registry,
    ) -> Option<Grants> {
        let name = m.identity();
        let Some(sha1) = ctx.probe.identity_sha1(&name) else {
            let _ = writeln!(
                out,
                "  keychain: no valid {name} here, so nothing to grant; the Keychain may ask, as before"
            );
            return None;
        };
        if let Ok(kc) = Keychain::open(&self.keychain) {
            codesign_key(out, &kc, &sha1, &name, &self.pw);
        }
        let (app_dir, _) = layout::app_dir(ctx, m, reg);
        match Grants::start(self, sha1, app_dir, temp_dirs(ctx)) {
            Ok(g) => {
                let _ = writeln!(
                    out,
                    "  keychain: password checked; each new build is added to its product's Keychain items"
                );
                Some(g)
            }
            Err(e) => {
                let _ = writeln!(
                    out,
                    "  keychain: could not start the grant service ({e}); the Keychain may ask, as before"
                );
                None
            }
        }
    }
}

/// Asks the password and starts the grant service: what `install` and
/// `update` do before their first installer.
pub fn begin(
    ctx: &Ctx,
    out: &mut dyn Write,
    m: &Manifest,
    reg: &Registry,
    tenants: &[String],
) -> Option<Grants> {
    Password::ask(ctx, out, m, tenants)?.start(ctx, out, m, reg)
}

/// The folders an installer stages a build in besides its own: `$TMPDIR`
/// and `/tmp` (Kludge's `kludge-stage.XXXXXX`).
fn temp_dirs(ctx: &Ctx) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    let tmp = ctx
        .var("TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    for d in [tmp, PathBuf::from("/tmp")] {
        if let Ok(c) = d.canonicalize()
            && !v.contains(&c)
        {
            v.push(c);
        }
    }
    v
}

// ---------------------------------------------------------- codesign's key

/// Design 7: when the identity's private key has a partition list without
/// `codesign:`, adds `apple-tool:`, `apple:` and `codesign:` (keeping what
/// is there), so codesign signs with no dialog. Says so once; silent when
/// nothing is needed.
fn codesign_key(out: &mut dyn Write, kc: &Keychain, sha1: &str, name: &str, pw: &str) {
    let key = match kc.identity_key(sha1) {
        Ok(Some(k)) => k,
        Ok(None) => {
            let _ = writeln!(
                out,
                "  keychain: {name}'s private key isn't in {}",
                kc.path().display()
            );
            return;
        }
        Err(e) => {
            let _ = writeln!(out, "  keychain: could not read {name}'s key ({e})");
            return;
        }
    };
    let Some(list) = key.partitions else {
        return;
    };
    if list.iter().any(|p| p == "codesign:") {
        return;
    }
    if key.alike != 1 {
        let _ = writeln!(
            out,
            "  keychain: {} private keys are labelled {:?}, so codesign's access is left alone",
            key.alike, key.label
        );
        return;
    }
    let new = keychain::with_partitions(&list, &CODESIGN_PARTITIONS);
    let line = match SecurityLine::key_partitions(&key.label, &new, kc.path()) {
        Ok(l) => l,
        Err(e) => {
            let _ = writeln!(out, "  keychain: {name}'s key: {e}");
            return;
        }
    };
    let ran = keychain::run_security(&[line], pw);
    let now = kc
        .identity_key(sha1)
        .ok()
        .flatten()
        .and_then(|k| k.partitions)
        .unwrap_or_default();
    if now.iter().any(|p| p == "codesign:") {
        let _ = writeln!(
            out,
            "  keychain: codesign may now use the {name} key without asking (once per Mac)"
        );
    } else {
        let why = match ran {
            Ok((_, text)) => keychain::security_errors(&text).join("; "),
            Err(e) => e,
        };
        let _ = writeln!(
            out,
            "  keychain: could not let codesign use the {name} key ({why}); codesign may ask (Always Allow)"
        );
    }
}

/// `klug identity create`'s step: asks the password only when codesign's
/// key needs it.
pub fn identity_key_step(ctx: &Ctx, out: &mut dyn Write, name: &str) {
    if !cfg!(target_os = "macos")
        || ctx.os != "macos"
        || layout::scratch(ctx)
        || !ctx.answers.terminal()
    {
        return;
    }
    let Some(sha1) = ctx.probe.identity_sha1(name) else {
        return;
    };
    let Ok(path) = keychain::login_keychain() else {
        return;
    };
    let Ok(kc) = Keychain::open(&path) else {
        return;
    };
    let needed = matches!(
        kc.identity_key(&sha1),
        Ok(Some(k)) if k.partitions.as_ref().is_some_and(|l| !l.iter().any(|p| p == "codesign:"))
    );
    if !needed {
        return;
    }
    if let Some(pw) = ask_password(ctx, out, KEY_PROMPT, &|p| kc.check_password(p)) {
        codesign_key(out, &kc, &sha1, name, &pw);
    }
}

// ------------------------------------------------------------- the scope

/// The product being installed: where its builds may be, its items, and
/// what happened to them.
#[derive(Debug, Default)]
pub struct Scope {
    pub tenant: String,
    /// `<repo>/products/<tenant>`.
    pub products: PathBuf,
    /// Where its binaries and apps go (klug.toml's `binaries` and `apps`).
    pub installed: Vec<PathBuf>,
    /// `$TMPDIR` and `/tmp`, canonical.
    pub tmp: Vec<PathBuf>,
    pub wanted: Wanted,
    /// Requests its installer made.
    pub requests: usize,
    /// Items granted to a build.
    pub granted: BTreeSet<String>,
    /// Items some build of this run satisfies.
    pub covered: BTreeSet<String>,
    /// Items a build was sent for but whose access list doesn't trust it.
    pub untrusted: BTreeSet<String>,
    /// What went wrong (each once, whichever build hit it).
    pub failed: BTreeSet<String>,
}

impl Scope {
    pub fn new(ctx: &Ctx, name: &str, t: &Tenant, app_dir: &Path, tmp: &[PathBuf]) -> Scope {
        Scope {
            tenant: name.to_string(),
            products: ctx.repo.join("products").join(name),
            installed: t
                .binaries
                .iter()
                .chain(&t.apps)
                .map(|p| layout::path(ctx, p, app_dir))
                .collect(),
            tmp: tmp.to_vec(),
            wanted: Wanted::of(t),
            ..Scope::default()
        }
    }

    /// The path, when it is one of this product's builds: inside
    /// `products/<t>/`; one of its binaries or apps where they go, or
    /// staged beside them (`<name>.new`, `.<name>.new`); or in a
    /// `<t>-stage.*` folder in `$TMPDIR` or `/tmp` under one of its
    /// binaries' names. Never a symbolic link.
    pub fn allowed(&self, path: &Path) -> std::result::Result<PathBuf, String> {
        if !path.is_absolute() {
            return Err("not an absolute path".to_string());
        }
        let md = path
            .symlink_metadata()
            .map_err(|_| "no such file".to_string())?;
        if md.file_type().is_symlink() {
            return Err("a symbolic link".to_string());
        }
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Err("no file name".to_string());
        };
        let parent = parent.canonicalize().map_err(|e| e.to_string())?;
        let full = parent.join(name);
        if let Ok(p) = self.products.canonicalize()
            && full.starts_with(&p)
        {
            return Ok(full);
        }
        let name = name.to_string_lossy();
        let mut names: Vec<String> = Vec::new();
        for i in &self.installed {
            let Some(base) = i.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            if i.parent()
                .and_then(|p| p.canonicalize().ok())
                .is_some_and(|p| p == parent)
                && [base.clone(), format!("{base}.new"), format!(".{base}.new")]
                    .contains(&name.to_string())
            {
                return Ok(full);
            }
            names.push(base);
        }
        let staged = parent
            .parent()
            .is_some_and(|p| self.tmp.iter().any(|t| t == p))
            && parent.file_name().is_some_and(|d| {
                d.to_string_lossy()
                    .starts_with(&format!("{}-stage.", self.tenant))
            });
        if staged && names.iter().any(|n| *n == name) {
            return Ok(full);
        }
        Err(format!(
            "not in products/{}, where its binaries go, or its staging folder",
            self.tenant
        ))
    }

    /// What klug says when the product's installer is done.
    pub fn summary(&self) -> Vec<String> {
        let t = &self.tenant;
        let mut v = Vec::new();
        if self.wanted.is_empty() {
            return v;
        }
        if self.requests == 0 {
            v.push(format!(
                "keychain: {t}: its installer asked for no grant; its new build may ask the Keychain, as before"
            ));
            return v;
        }
        if !self.granted.is_empty() {
            v.push(format!(
                "keychain: {t}: granted {} (no Keychain dialog for {})",
                join(&self.granted),
                if self.granted.len() == 1 {
                    "it"
                } else {
                    "them"
                }
            ));
        }
        let need: BTreeSet<String> = self.untrusted.difference(&self.covered).cloned().collect();
        if !need.is_empty() {
            v.push(format!(
                "keychain: {t}: {} need{} one Always Allow (the access list trusts only an older signature); later builds are granted",
                join(&need),
                if need.len() == 1 { "s" } else { "" }
            ));
        }
        for f in &self.failed {
            v.push(format!("keychain: {t}: {f}"));
        }
        v
    }
}

fn join(items: &BTreeSet<String>) -> String {
    items.iter().cloned().collect::<Vec<_>>().join(", ")
}

// ------------------------------------------------------------ the service

struct Shared {
    keychain: PathBuf,
    leaf: String,
    password: Zeroizing<String>,
    scope: Mutex<Option<Scope>>,
    stop: AtomicBool,
}

/// The grant service of one run: a Unix socket in a fresh 0700 folder,
/// answered on its own thread until dropped.
pub struct Grants {
    dir: PathBuf,
    sock: PathBuf,
    link: PathBuf,
    app_dir: PathBuf,
    tmp: Vec<PathBuf>,
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Grants {
    /// Starts serving: grants go to `keychain` (the login keychain, or a
    /// scratch one in tests) for builds whose leaf certificate is `leaf`.
    fn start(pw: Password, leaf: String, app_dir: PathBuf, tmp: Vec<PathBuf>) -> Result<Grants> {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("klug-grant-{}-{nanos:08x}", std::process::id()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(|e| format!("create {}: {e}", dir.display()))?;
        let sock = dir.join("sock");
        let link = dir.join(LINK_NAME);
        let started = (|| -> Result<UnixListener> {
            let l =
                UnixListener::bind(&sock).map_err(|e| format!("bind {}: {e}", sock.display()))?;
            std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o600)).map_err(w)?;
            let exe = std::env::current_exe().map_err(w)?;
            std::os::unix::fs::symlink(&exe, &link).map_err(w)?;
            Ok(l)
        })();
        let listener = match started {
            Ok(l) => l,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(e);
            }
        };
        let shared = Arc::new(Shared {
            keychain: pw.keychain,
            leaf,
            password: pw.pw,
            scope: Mutex::new(None),
            stop: AtomicBool::new(false),
        });
        let s = shared.clone();
        let thread = std::thread::spawn(move || {
            for conn in listener.incoming() {
                if s.stop.load(Ordering::SeqCst) {
                    break;
                }
                if let Ok(stream) = conn {
                    s.answer(stream);
                }
            }
        });
        Ok(Grants {
            dir,
            sock,
            link,
            app_dir,
            tmp,
            shared,
            thread: Some(thread),
        })
    }

    /// What every installer gets: the hook and the socket.
    pub fn env(&self) -> Vec<(String, String)> {
        vec![
            (ENV_GRANT.to_string(), self.link.display().to_string()),
            (ENV_SOCK.to_string(), self.sock.display().to_string()),
        ]
    }

    /// The product whose installer runs next: only its builds and items.
    pub fn enter(&self, ctx: &Ctx, name: &str, t: &Tenant) {
        let scope = Scope::new(ctx, name, t, &self.app_dir, &self.tmp);
        *self.shared.scope.lock().unwrap_or_else(|e| e.into_inner()) = Some(scope);
    }

    /// Its installer is done: what was granted, what needs Always Allow.
    pub fn leave(&self, out: &mut dyn Write) {
        let scope = self
            .shared
            .scope
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        for line in scope.map(|s| s.summary()).unwrap_or_default() {
            let _ = writeln!(out, "  {line}");
        }
    }
}

impl Drop for Grants {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        // Wakes the accept loop so it sees `stop`.
        let _ = UnixStream::connect(&self.sock);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        let _ = std::fs::remove_file(&self.link);
        let _ = std::fs::remove_file(&self.sock);
        let _ = std::fs::remove_dir(&self.dir);
    }
}

/// Whether the peer runs as this user (getpeereid).
fn same_user(s: &UnixStream) -> bool {
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    {
        use std::os::fd::AsRawFd;
        let (mut uid, mut gid) = (0, 0);
        // SAFETY: a connected socket and two out-parameters.
        let ok = unsafe { libc::getpeereid(s.as_raw_fd(), &mut uid, &mut gid) } == 0;
        // SAFETY: a plain call.
        ok && uid == unsafe { libc::geteuid() }
    }
    #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
    {
        let _ = s;
        false
    }
}

impl Shared {
    fn answer(&self, mut stream: UnixStream) {
        if !same_user(&stream) {
            let _ = stream.write_all(b"klug grant: refused: another user\n");
            return;
        }
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let mut buf = Vec::new();
        let _ = (&mut stream).take(64 * 1024).read_to_end(&mut buf);
        let text = String::from_utf8_lossy(&buf);
        let paths: Vec<PathBuf> = text
            .lines()
            .filter(|l| !l.is_empty())
            .map(PathBuf::from)
            .collect();
        let mut lines = Vec::new();
        {
            let mut guard = self.scope.lock().unwrap_or_else(|e| e.into_inner());
            match guard.as_mut() {
                None => lines
                    .push("klug grant: no product is being installed; nothing granted".to_string()),
                Some(scope) => {
                    scope.requests += 1;
                    for p in &paths {
                        lines.extend(self.grant(scope, p));
                    }
                }
            }
        }
        let mut answer = lines.join("\n");
        answer.push('\n');
        let _ = stream.write_all(answer.as_bytes());
    }

    /// One build: checked, then added to each of the product's items that
    /// trusts it and doesn't have it yet.
    fn grant(&self, scope: &mut Scope, path: &Path) -> Vec<String> {
        let shown = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let refused = |why: String| vec![format!("klug grant: {shown}: refused: {why}")];
        if scope.wanted.is_empty() {
            return vec![format!(
                "klug grant: {shown}: {} keeps no Keychain items; nothing to grant",
                scope.tenant
            )];
        }
        let full = match scope.allowed(path) {
            Ok(p) => p,
            Err(why) => return refused(why),
        };
        let code = match Code::open(&full) {
            Ok(c) => c,
            Err(e) => return refused(e),
        };
        if let Err(e) = code.check_leaf(&self.leaf) {
            return refused(format!("not signed with klug's identity ({e})"));
        }
        let (id, cdhash) = match code.info() {
            Ok(i) => i,
            Err(e) => return refused(e),
        };
        let pid = format!("cdhash:{cdhash}");
        let who = format!("{id} ({})", &cdhash[..cdhash.len().min(8)]);
        let found = match Keychain::open(&self.keychain).and_then(|kc| kc.find(&scope.wanted)) {
            Ok(f) => f,
            Err(e) => {
                return vec![format!(
                    "klug grant: {who}: could not read the Keychain ({e})"
                )];
            }
        };
        let mut todo: Vec<(Item, Vec<String>)> = Vec::new();
        let mut already: BTreeSet<String> = BTreeSet::new();
        let kc = Keychain::open(&self.keychain).ok();
        for f in &found {
            let name = f.item.name();
            let access = match f.access() {
                Ok(a) => a,
                Err(e) => {
                    scope.failed.insert(format!("{name}: {e}"));
                    continue;
                }
            };
            if !access.trusts(&code) {
                scope.untrusted.insert(name);
                continue;
            }
            scope.covered.insert(name.clone());
            match access.partitions {
                Some(list) if !list.contains(&pid) => {
                    // `security` matches an internet password by server,
                    // account, protocol, port and path: written only when
                    // those name this item alone.
                    if f.item.kind == Kind::Internet
                        && !matches!(kc.as_ref().map(|k| k.internet_alike(&f.item)), Some(Ok(1)))
                    {
                        scope.failed.insert(format!(
                            "{name}: left alone (another internet password has the same server, account, protocol, port and path)"
                        ));
                        continue;
                    }
                    todo.push((f.item.clone(), keychain::with_partitions(&list, &[&pid])));
                }
                _ => {
                    already.insert(name);
                }
            }
        }
        let mut lines = Vec::new();
        if !todo.is_empty() {
            let (granted, failed, why) = self.write(&todo, &pid, &scope.wanted);
            if !granted.is_empty() {
                lines.push(format!("klug grant: {who}: granted {}", join(&granted)));
            }
            if !failed.is_empty() {
                lines.push(format!(
                    "klug grant: {who}: could not grant {} ({why})",
                    join(&failed)
                ));
                scope
                    .failed
                    .insert(format!("not granted: {} ({why})", join(&failed)));
            }
            scope.granted.extend(granted);
        }
        if !already.is_empty() {
            lines.push(format!(
                "klug grant: {who}: already allowed: {}",
                join(&already)
            ));
        }
        if lines.is_empty() {
            lines.push(format!(
                "klug grant: {who}: nothing to grant (no item of {}'s trusts it)",
                scope.tenant
            ));
        }
        lines
    }

    /// Sets each item's new list with `security -i`, then reads every
    /// list back: (granted, not granted, why).
    fn write(
        &self,
        todo: &[(Item, Vec<String>)],
        pid: &str,
        wanted: &Wanted,
    ) -> (BTreeSet<String>, BTreeSet<String>, String) {
        let mut lines = Vec::new();
        let mut why = Vec::new();
        for (item, list) in todo {
            match SecurityLine::partitions(item, list, &self.keychain) {
                Ok(l) => lines.push(l),
                Err(e) => why.push(e),
            }
        }
        match keychain::run_security(&lines, &self.password) {
            Ok((_, text)) => why.extend(keychain::security_errors(&text)),
            Err(e) => why.push(e),
        }
        let now = Keychain::open(&self.keychain).and_then(|kc| kc.find(wanted));
        let (mut granted, mut failed) = (BTreeSet::new(), BTreeSet::new());
        for (item, _) in todo {
            let ok = now.as_ref().is_ok_and(|found| {
                found.iter().any(|f| {
                    f.item == *item
                        && f.access()
                            .ok()
                            .and_then(|a| a.partitions)
                            .is_some_and(|l| l.iter().any(|p| p == pid))
                })
            });
            if ok {
                granted.insert(item.name());
            } else {
                failed.insert(item.name());
            }
        }
        if why.is_empty() {
            why.push("the list did not change".to_string());
        }
        (granted, failed, why.join("; "))
    }
}

// ------------------------------------------------------------ the commands

/// `klug grant <path>…`: what an installer runs after it signs a build.
/// Prints klug's answer; always exits 0 (a grant never fails an install).
pub fn client(sock: Option<String>, paths: &[String], out: &mut dyn Write) -> i32 {
    let Some(sock) = sock.filter(|s| !s.is_empty()) else {
        let _ = writeln!(
            out,
            "klug grant: not run by klug ({ENV_SOCK} is unset); nothing granted"
        );
        return 0;
    };
    if paths.is_empty() {
        let _ = writeln!(out, "usage: klug grant <path>...");
        return 0;
    }
    let cwd = std::env::current_dir().unwrap_or_default();
    let mut req = String::new();
    for p in paths {
        if p.contains(['\n', '\r']) {
            let _ = writeln!(out, "klug grant: a path with a line break; skipped");
            continue;
        }
        req.push_str(&cwd.join(p).display().to_string());
        req.push('\n');
    }
    let talk = || -> std::io::Result<String> {
        let mut s = UnixStream::connect(&sock)?;
        s.set_read_timeout(Some(Duration::from_secs(300)))?;
        s.write_all(req.as_bytes())?;
        s.shutdown(std::net::Shutdown::Write)?;
        let mut answer = String::new();
        s.read_to_string(&mut answer)?;
        Ok(answer)
    };
    match talk() {
        Ok(a) => {
            let _ = write!(out, "{a}");
        }
        Err(e) => {
            let _ = writeln!(out, "klug grant: {e}; nothing granted");
        }
    }
    let _ = out.flush();
    0
}

/// `klug grant …`: `--list`, the test-only `--serve`, else the client.
pub fn command(ctx: &Ctx, out: &mut dyn Write, rest: &[String]) -> Result<i32> {
    match rest.first().map(String::as_str) {
        Some("--list") => list(ctx, out),
        Some("--serve") => serve(ctx, out, &rest[1..]),
        _ => Ok(client(ctx.var(ENV_SOCK), rest, out)),
    }
}

/// `klug grant --list`: each product's items in the login keychain, read
/// by their attributes and access (no password, no secret, no dialog).
fn list(ctx: &Ctx, out: &mut dyn Write) -> Result<i32> {
    let m = Manifest::load(&ctx.repo)?;
    let path = keychain::login_keychain()?;
    let kc = Keychain::open(&path)?;
    let name = m.identity();
    let sha1 = ctx
        .probe
        .identity_sha1(&name)
        .map(|s| s.to_ascii_lowercase());
    writeln!(
        out,
        "{} ({name}: {})",
        tilde(&path, &ctx.home),
        sha1.as_deref().unwrap_or("missing")
    )
    .map_err(w)?;
    if let Some(h) = &sha1 {
        let state = match kc.identity_key(h) {
            Ok(Some(k)) if k.alike != 1 => format!(
                "{} private keys are labelled {:?}, so klug leaves codesign's access alone",
                k.alike, k.label
            ),
            Ok(Some(k)) => match k.partitions {
                Some(l) if l.iter().any(|p| p == "codesign:") => {
                    "codesign may use it without asking".to_string()
                }
                Some(l) => format!(
                    "its partition list ({}) has no codesign:, so codesign may ask; the next klug update adds it",
                    l.join(", ")
                ),
                None => "no partition list".to_string(),
            },
            Ok(None) => "its private key is not in this keychain".to_string(),
            Err(e) => e,
        };
        writeln!(out, "{name}'s key: {state}").map_err(w)?;
    }
    for n in m.names() {
        let t = m.get(&n)?;
        let want = Wanted::of(t);
        if want.is_empty() {
            continue;
        }
        let found = kc.find(&want)?;
        if found.is_empty() {
            writeln!(out, "{n}: no items").map_err(w)?;
        }
        for f in found {
            let a = f.access()?;
            let parts = match &a.partitions {
                Some(l) if l.len() == 1 => "1 partition ID".to_string(),
                Some(l) => format!("{} partition IDs", l.len()),
                None => "no partition list".to_string(),
            };
            let reqs = a.requirements();
            let ours = sha1.as_ref().is_some_and(|h| {
                reqs.iter()
                    .any(|r| r.to_ascii_lowercase().contains(&format!("h\"{h}\"")))
            });
            writeln!(
                out,
                "{n}: {}  ({parts}; {})",
                f.item.name(),
                if ours {
                    "klug grants it to new builds"
                } else {
                    "needs one Always Allow from a new build first"
                }
            )
            .map_err(w)?;
            for r in reqs {
                writeln!(out, "    trusts: {r}").map_err(w)?;
            }
        }
    }
    Ok(0)
}

/// `klug grant --serve --keychain <file> --identity <sha1> --tenant <t>
/// -- <command…>` (tools/klug/scripts/grant-test.sh): the grant service
/// against a scratch keychain, for one command. The keychain's password
/// is the first line on stdin. Never the login keychain.
fn serve(ctx: &Ctx, out: &mut dyn Write, args: &[String]) -> Result<i32> {
    let usage = "usage: klug grant --serve --keychain <file> --identity <sha1> --tenant <t> -- <command...>";
    let split = args.iter().position(|a| a == "--").ok_or(usage)?;
    let (opts, cmd) = (&args[..split], &args[split + 1..]);
    let opt = |k: &str| {
        opts.iter()
            .position(|a| a == k)
            .and_then(|i| opts.get(i + 1))
            .cloned()
    };
    let (Some(kc_path), Some(leaf), Some(tenant)) =
        (opt("--keychain"), opt("--identity"), opt("--tenant"))
    else {
        return Err(usage.to_string());
    };
    if cmd.is_empty() {
        return Err(usage.to_string());
    }
    let kc_path = PathBuf::from(kc_path)
        .canonicalize()
        .map_err(|e| format!("--keychain: {e}"))?;
    let login = keychain::login_keychain()
        .ok()
        .and_then(|p| p.canonicalize().ok());
    if login.as_ref() == Some(&kc_path)
        || kc_path
            .file_name()
            .is_some_and(|n| n == "login.keychain-db")
    {
        return Err("klug grant --serve never uses the login keychain".to_string());
    }
    let m = Manifest::load(&ctx.repo)?;
    let t = m.get(&tenant)?;
    let kc = Keychain::open(&kc_path)?;
    let pw = ctx.answers.secret().unwrap_or_default();
    let mut env: Vec<(String, String)> = Vec::new();
    let grants = if kc.check_password(&pw)? {
        codesign_key(out, &kc, &leaf, "test identity", &pw);
        let app_dir = ctx
            .var("APP_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| ctx.home.join("Applications"));
        let g = Grants::start(
            Password {
                pw,
                keychain: kc_path,
            },
            leaf,
            app_dir,
            temp_dirs(ctx),
        )?;
        g.enter(ctx, &tenant, t);
        env = g.env();
        Some(g)
    } else {
        writeln!(
            out,
            "klug grant: wrong password for {}; no grants",
            kc_path.display()
        )
        .map_err(w)?;
        None
    };
    out.flush().map_err(w)?;
    let mut c = std::process::Command::new(&cmd[0]);
    c.args(&cmd[1..]);
    ctx.child_env(&mut c);
    for (k, v) in &env {
        c.env(k, v);
    }
    let status = c.status().map_err(|e| format!("{}: {e}", cmd[0]))?;
    if let Some(g) = &grants {
        g.leave(out);
    }
    drop(grants);
    Ok(status.code().unwrap_or(1))
}

/// Whether klug runs as the installers' hook (`$KLUG_GRANT`, a link named
/// `klug-grant`): then it is `klug grant` whatever the arguments.
pub fn invoked_as_hook(argv0: &str) -> bool {
    Path::new(argv0).file_name().is_some_and(|n| n == LINK_NAME)
}

/// For main: the hook's or `klug grant <path>`'s work, with no checkout
/// needed. None when this is not a client call.
pub fn main_client(argv0: &str, args: &[String]) -> Option<i32> {
    let paths: &[String] = if invoked_as_hook(argv0) {
        args
    } else if args.first().map(String::as_str) == Some("grant")
        && !matches!(args.get(1).map(String::as_str), Some("--list" | "--serve"))
    {
        &args[1..]
    } else {
        return None;
    };
    Some(client(
        std::env::var(ENV_SOCK).ok(),
        paths,
        &mut std::io::stdout(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Answers, probe::System};
    use std::cell::RefCell;
    use std::collections::VecDeque;

    struct Lines(RefCell<VecDeque<String>>, bool);

    impl Answers for Lines {
        fn line(&self) -> Option<String> {
            self.0.borrow_mut().pop_front()
        }
        fn terminal(&self) -> bool {
            self.1
        }
    }

    fn ctx(answers: &[&str], terminal: bool) -> Ctx {
        let root = std::env::temp_dir().join(format!("klug-grant-unit-{}", std::process::id()));
        Ctx {
            repo: root.join("repo"),
            home: root.join("home"),
            klug_home: root.join("klughome"),
            env: Vec::new(),
            probe: Box::new(System),
            echo: false,
            os: "macos".to_string(),
            isolated: true,
            answers: Box::new(Lines(
                RefCell::new(answers.iter().map(|s| s.to_string()).collect()),
                terminal,
            )),
        }
    }

    const MANIFEST: &str = "[klug]\n[tenant.a]\nupstream='u'\ntag='v1.0.0'\nversion=['a']\ninstall=['x']\nkeychain=[['dev.test.a','db-key']]\n[tenant.b]\nupstream='u'\ntag='v1.0.0'\nversion=['b']\ninstall=['x']\n";

    #[test]
    fn an_empty_line_skips_and_means_no_grants() {
        let c = ctx(&[""], true);
        let mut out = Vec::new();
        let checked = RefCell::new(0);
        let pw = ask_password(&c, &mut out, PROMPT, &|_| {
            *checked.borrow_mut() += 1;
            Ok(true)
        });
        assert!(pw.is_none());
        assert_eq!(*checked.borrow(), 0, "nothing was checked");
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with(PROMPT), "{text}");
        assert!(text.contains("keychain: skipped"), "{text}");
    }

    #[test]
    fn three_tries_then_none_and_the_password_is_never_written() {
        let c = ctx(&["wrong1", "wrong2", "s3cret pw"], true);
        let mut out = Vec::new();
        let pw = ask_password(&c, &mut out, PROMPT, &|p| Ok(p == "s3cret pw"));
        assert_eq!(pw.as_deref().map(String::as_str), Some("s3cret pw"));
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.contains("(2 more tries)") && text.contains("(1 more try)"),
            "{text}"
        );
        assert!(
            !text.contains("s3cret") && !text.contains("wrong1"),
            "{text}"
        );

        let c = ctx(&["a", "b", "c", "d"], true);
        let mut out = Vec::new();
        assert!(ask_password(&c, &mut out, PROMPT, &|_| Ok(false)).is_none());
        assert!(
            String::from_utf8(out)
                .unwrap()
                .contains("three wrong passwords")
        );
    }

    #[test]
    fn asked_only_at_a_terminal_for_products_with_items_and_never_scratch() {
        let m = Manifest::parse(MANIFEST).unwrap();
        let a = vec!["a".to_string()];
        let b = vec!["b".to_string()];
        let mac = cfg!(target_os = "macos");
        assert_eq!(wanted(&ctx(&[], true), &m, &a), mac);
        assert!(!wanted(&ctx(&[], false), &m, &a), "not a terminal");
        assert!(!wanted(&ctx(&[], true), &m, &b), "b has no items");
        let mut c = ctx(&[], true);
        c.env.push(("KLUG_SCRATCH".into(), "1".into()));
        assert!(!wanted(&c, &m, &a), "a scratch run");
        let mut c = ctx(&[], true);
        c.os = "linux".into();
        assert!(!wanted(&c, &m, &a), "linux");
        // Not asked means nothing is read from the terminal.
        let c = ctx(&["typed"], false);
        let mut out = Vec::new();
        assert!(Password::ask(&c, &mut out, &m, &a).is_none());
        assert!(out.is_empty());
    }

    #[test]
    fn the_path_allowlist() {
        let root = std::env::temp_dir().join(format!("klug-grant-allow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mk = |p: &str| {
            let p = root.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "x").unwrap();
            p
        };
        let tmp = root.join("tmp");
        std::fs::create_dir_all(&tmp).unwrap();
        let scope = Scope {
            tenant: "kludge".into(),
            products: root.join("repo/products/kludge"),
            installed: vec![root.join("bin/kludge"), root.join("Apps/K.app")],
            tmp: vec![tmp.canonicalize().unwrap()],
            ..Scope::default()
        };
        for ok in [
            "repo/products/kludge/target/release/kludge",
            "repo/products/kludge/dist/K.app",
            "bin/kludge",
            "bin/kludge.new",
            "bin/.kludge.new",
            "Apps/.K.app.new",
            "tmp/kludge-stage.Ab12Cd/kludge",
        ] {
            assert!(scope.allowed(&mk(ok)).is_ok(), "{ok}");
        }
        for bad in [
            "repo/products/pluck/target/release/pluck",
            "repo/products/kludge-other/kludge",
            "bin/pluck",
            "bin/kludge.old",
            "elsewhere/kludge",
            "tmp/pluck-stage.Ab12Cd/kludge",
            "tmp/kludge-stage.Ab12Cd/other",
            "tmp/kludge",
        ] {
            assert!(scope.allowed(&mk(bad)).is_err(), "{bad}");
        }
        // `..` can't climb out, a link is refused, and so is a missing path.
        let sneaky = root.join("repo/products/kludge/../pluck/target/release/pluck");
        assert!(scope.allowed(&sneaky).is_err());
        let link = root.join("repo/products/kludge/link");
        std::os::unix::fs::symlink(root.join("elsewhere/kludge"), &link).unwrap();
        assert!(scope.allowed(&link).is_err());
        assert!(scope.allowed(&root.join("bin/missing")).is_err());
        assert!(scope.allowed(Path::new("relative/kludge")).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn summaries_name_what_needs_always_allow() {
        let mut s = Scope {
            tenant: "pluck".into(),
            wanted: Wanted {
                pairs: vec![("dev.dhishumb.pluck".into(), "db-key".into())],
                services: vec!["Pluck".into()],
                creators: vec![],
            },
            ..Scope::default()
        };
        assert!(s.summary()[0].contains("its installer asked for no grant"));
        s.requests = 2;
        s.granted.insert("dev.dhishumb.pluck db-key".into());
        s.covered.insert("dev.dhishumb.pluck db-key".into());
        // Another binary of the same run was not trusted by the db-key,
        // but one was: only the Secrets need Always Allow.
        s.untrusted.insert("dev.dhishumb.pluck db-key".into());
        s.untrusted.insert("Pluck 2".into());
        s.untrusted.insert("Pluck 995".into());
        let v = s.summary();
        assert_eq!(v.len(), 2, "{v:?}");
        assert!(v[0].contains("granted dev.dhishumb.pluck db-key"), "{v:?}");
        assert!(
            v[1].contains("Pluck 2, Pluck 995 need one Always Allow"),
            "{v:?}"
        );
        let none = Scope::default();
        assert!(none.summary().is_empty());
    }

    #[test]
    fn the_hook_is_one_word_and_works_without_a_service() {
        assert!(invoked_as_hook("/var/folders/x/klug-grant-1-2/klug-grant"));
        assert!(!invoked_as_hook("/Users/me/klug"));
        let mut out = Vec::new();
        assert_eq!(client(None, &["/x".to_string()], &mut out), 0);
        assert!(String::from_utf8(out).unwrap().contains("nothing granted"));
        let mut out = Vec::new();
        assert_eq!(
            client(Some("/nonexistent/sock".into()), &["/x".into()], &mut out),
            0
        );
        assert!(String::from_utf8(out).unwrap().contains("nothing granted"));
    }
}
