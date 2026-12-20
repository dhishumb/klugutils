//! `klug snapshot` and `klug verify`: the visible surface, per "The rule"
//! in docs/PLAN.md, recorded and compared.
//!
//! Recorded: each binary (where it lives, its version, size, sha256,
//! signature), each .app (version, signature), LaunchAgent plists and
//! systemd units (mode, sha256), sockets (present or not), config files
//! (mode, sha256), config and data directories (their top-level names, modes
//! and sizes; nothing inside a store is read), Keychain items (whether
//! they exist; never a value) and the `/Library` paths a product's own
//! opt-in step leaves (`system`: whether each exists, nothing else; klug
//! never creates, changes or removes them).

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Ctx;
use crate::layout;
use crate::live::version_of;
use crate::manifest::Manifest;
use crate::registry::Registry;
use crate::util::{Result, hostname, now_secs, private_dir, sha256_file, tilde, timestamp};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub name: String,
    pub created: String,
    /// The first registry run whose installs came after this snapshot (the
    /// migrate run that took it, else the next run); verify expects their
    /// new versions. Older snapshots lack it.
    #[serde(default)]
    pub since_run: Option<i64>,
    pub host: String,
    pub os: String,
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DirItem {
    pub name: String,
    pub kind: String,
    pub mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Entry {
    Binary {
        tenant: String,
        path: String,
        exists: bool,
        link: Option<String>,
        version: Option<String>,
        size: Option<u64>,
        sha256: Option<String>,
        signature: Option<String>,
    },
    App {
        tenant: String,
        path: String,
        exists: bool,
        version: Option<String>,
        signature: Option<String>,
    },
    Agent {
        tenant: String,
        label: String,
        path: String,
        exists: bool,
        mode: Option<String>,
        sha256: Option<String>,
    },
    Systemd {
        tenant: String,
        unit: String,
        path: String,
        exists: bool,
        mode: Option<String>,
        sha256: Option<String>,
    },
    Socket {
        tenant: String,
        path: String,
        exists: bool,
    },
    File {
        tenant: String,
        path: String,
        exists: bool,
        mode: Option<String>,
        sha256: Option<String>,
    },
    Dir {
        tenant: String,
        path: String,
        exists: bool,
        mode: Option<String>,
        items: Vec<DirItem>,
    },
    Keychain {
        tenant: String,
        service: String,
        account: String,
        exists: bool,
    },
    /// A klug.toml `system` path: only whether it exists.
    System {
        tenant: String,
        path: String,
        exists: bool,
    },
}

impl Entry {
    pub fn kind(&self) -> &'static str {
        match self {
            Entry::Binary { .. } => "binary",
            Entry::App { .. } => "app",
            Entry::Agent { .. } => "agent",
            Entry::Systemd { .. } => "systemd",
            Entry::Socket { .. } => "socket",
            Entry::File { .. } => "file",
            Entry::Dir { .. } => "dir",
            Entry::Keychain { .. } => "keychain",
            Entry::System { .. } => "system",
        }
    }

    /// Whether the thing was there.
    pub fn exists(&self) -> bool {
        match self {
            Entry::Binary { exists, .. }
            | Entry::App { exists, .. }
            | Entry::Agent { exists, .. }
            | Entry::Systemd { exists, .. }
            | Entry::Socket { exists, .. }
            | Entry::File { exists, .. }
            | Entry::Dir { exists, .. }
            | Entry::Keychain { exists, .. }
            | Entry::System { exists, .. } => *exists,
        }
    }

    /// The klug.toml path of a socket, file or folder entry.
    pub fn moveable_path(&self) -> Option<&str> {
        match self {
            Entry::Socket { path, .. } | Entry::File { path, .. } | Entry::Dir { path, .. } => {
                Some(path)
            }
            _ => None,
        }
    }

    fn tenant(&self) -> &str {
        match self {
            Entry::Binary { tenant, .. }
            | Entry::App { tenant, .. }
            | Entry::Agent { tenant, .. }
            | Entry::Systemd { tenant, .. }
            | Entry::Socket { tenant, .. }
            | Entry::File { tenant, .. }
            | Entry::Dir { tenant, .. }
            | Entry::Keychain { tenant, .. }
            | Entry::System { tenant, .. } => tenant,
        }
    }

    /// What verify matches entries by: [`key`](Self::key), except that a
    /// config path is one entry whether it is a file, a folder or missing
    /// (a missing path is recorded as a file; `data/<t>` appears as a
    /// folder).
    pub fn match_key(&self) -> String {
        match self {
            Entry::File { tenant, path, .. } | Entry::Dir { tenant, path, .. } => {
                format!("{tenant} config {path}")
            }
            _ => self.key(),
        }
    }

    /// What identifies the entry across snapshots, as printed.
    pub fn key(&self) -> String {
        let (tenant, what) = match self {
            Entry::Binary { tenant, path, .. }
            | Entry::App { tenant, path, .. }
            | Entry::Socket { tenant, path, .. }
            | Entry::File { tenant, path, .. }
            | Entry::Dir { tenant, path, .. }
            | Entry::System { tenant, path, .. } => (tenant, path.clone()),
            Entry::Agent { tenant, label, .. } => (tenant, label.clone()),
            Entry::Systemd { tenant, unit, .. } => (tenant, unit.clone()),
            Entry::Keychain {
                tenant,
                service,
                account,
                ..
            } => (tenant, format!("{service} / {account}")),
        };
        format!("{tenant} {} {what}", self.kind())
    }
}

fn mode_of(md: &std::fs::Metadata) -> String {
    format!("{:04o}", md.mode() & 0o7777)
}

fn file_facts(path: &Path) -> (bool, Option<String>, Option<String>) {
    match std::fs::metadata(path) {
        Ok(md) if md.is_file() => (true, Some(mode_of(&md)), sha256_file(path).ok()),
        Ok(md) => (true, Some(mode_of(&md)), None),
        Err(_) => (false, None, None),
    }
}

/// `CFBundleShortVersionString` from an XML Info.plist; a binary one goes
/// through plutil first (macOS).
fn app_version(app: &Path) -> Option<String> {
    let plist = app.join("Contents/Info.plist");
    let bytes = std::fs::read(&plist).ok()?;
    let text = if bytes.starts_with(b"bplist") {
        let out = std::process::Command::new("/usr/bin/plutil")
            .args(["-convert", "xml1", "-o", "-"])
            .arg(&plist)
            .output()
            .ok()?;
        String::from_utf8_lossy(&out.stdout).into_owned()
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let at = text.find("<key>CFBundleShortVersionString</key>")?;
    let rest = &text[at..];
    let start = rest.find("<string>")? + "<string>".len();
    let end = rest[start..].find("</string>")?;
    Some(rest[start..start + end].trim().to_string())
}

fn dir_entry(tenant: &str, shown: &str, path: &Path) -> Entry {
    let Ok(md) = std::fs::metadata(path) else {
        return Entry::Dir {
            tenant: tenant.to_string(),
            path: shown.to_string(),
            exists: false,
            mode: None,
            items: vec![],
        };
    };
    let mut items = Vec::new();
    if let Ok(rd) = std::fs::read_dir(path) {
        for e in rd.flatten() {
            let Ok(m) = e.path().symlink_metadata() else {
                continue;
            };
            let ft = m.file_type();
            let kind = if ft.is_symlink() {
                "link"
            } else if ft.is_dir() {
                "dir"
            } else if ft.is_file() {
                "file"
            } else if ft.is_socket() {
                "socket"
            } else {
                "other"
            };
            items.push(DirItem {
                name: e.file_name().to_string_lossy().into_owned(),
                kind: kind.to_string(),
                mode: mode_of(&m),
                size: ft.is_file().then_some(m.len()),
            });
        }
    }
    items.sort_by(|a, b| a.name.cmp(&b.name));
    Entry::Dir {
        tenant: tenant.to_string(),
        path: shown.to_string(),
        exists: true,
        mode: Some(mode_of(&md)),
        items,
    }
}

fn socket_entry(tenant: &str, shown: &str, path: &Path) -> Entry {
    Entry::Socket {
        tenant: tenant.to_string(),
        path: shown.to_string(),
        exists: path
            .symlink_metadata()
            .map(|m| m.file_type().is_socket())
            .unwrap_or(false),
    }
}

/// A `system` path: whether anything is there (a link counts), nothing
/// read, followed or changed.
fn system_entry(tenant: &str, shown: &str, path: &Path) -> Entry {
    Entry::System {
        tenant: tenant.to_string(),
        path: shown.to_string(),
        exists: path.symlink_metadata().is_ok(),
    }
}

fn config_entry(tenant: &str, shown: &str, path: &Path) -> Entry {
    if path.is_dir() {
        return dir_entry(tenant, shown, path);
    }
    let (exists, mode, sha256) = file_facts(path);
    Entry::File {
        tenant: tenant.to_string(),
        path: shown.to_string(),
        exists,
        mode,
        sha256,
    }
}

/// The surface as it is now, for the selected tenants (and `[klug] config`).
pub fn take(ctx: &Ctx, m: &Manifest, reg: &Registry) -> Result<Vec<Entry>> {
    let mac = ctx.os == "macos";
    let (app_dir, _) = layout::app_dir(ctx, m, reg);
    let expand = |p: &str| layout::path(ctx, p, &app_dir);
    let mut entries = Vec::new();
    for p in &m.klug.config {
        entries.push(config_entry("shared", p, &expand(p)));
    }
    for name in m.names() {
        let t = m.get(&name)?;
        let selected = t.selected_here(&ctx.os, reg.tenant(&name)?.and_then(|r| r.selected));
        if !selected {
            continue;
        }
        let tenant = name.as_str();
        for b in &t.binaries {
            let path = expand(b);
            let lmd = path.symlink_metadata().ok();
            let link = lmd
                .as_ref()
                .filter(|m| m.file_type().is_symlink())
                .and_then(|_| std::fs::read_link(&path).ok())
                .map(|l| l.display().to_string());
            let md = std::fs::metadata(&path).ok();
            let exists = md.is_some();
            entries.push(Entry::Binary {
                tenant: tenant.to_string(),
                path: b.clone(),
                exists,
                link,
                version: if exists {
                    version_of(ctx, &[b.clone(), "--version".to_string()])
                } else {
                    None
                },
                size: md.as_ref().map(|m| m.len()),
                sha256: if exists {
                    sha256_file(&path).ok()
                } else {
                    None
                },
                signature: if exists {
                    ctx.probe.signature(&path)
                } else {
                    None
                },
            });
        }
        if mac {
            for a in &t.apps {
                let path = expand(a);
                let exists = path.is_dir();
                entries.push(Entry::App {
                    tenant: tenant.to_string(),
                    // Where it is, not `$APP_DIR/...`: the app folder is
                    // part of the surface.
                    path: tilde(&path, &ctx.home),
                    exists,
                    version: if exists { app_version(&path) } else { None },
                    signature: if exists {
                        ctx.probe.signature(&path)
                    } else {
                        None
                    },
                });
            }
            for label in &t.agents {
                let shown = format!("~/Library/LaunchAgents/{label}.plist");
                let (exists, mode, sha256) = file_facts(&expand(&shown));
                entries.push(Entry::Agent {
                    tenant: tenant.to_string(),
                    label: label.clone(),
                    path: shown,
                    exists,
                    mode,
                    sha256,
                });
            }
            for (service, account) in &t.keychain {
                entries.push(Entry::Keychain {
                    tenant: tenant.to_string(),
                    service: service.clone(),
                    account: account.clone(),
                    exists: ctx.probe.keychain_item_exists(service, account)?,
                });
            }
        } else {
            for unit in &t.systemd {
                let shown = format!("~/.config/systemd/user/{unit}");
                let (exists, mode, sha256) = file_facts(&expand(&shown));
                entries.push(Entry::Systemd {
                    tenant: tenant.to_string(),
                    unit: unit.clone(),
                    path: shown,
                    exists,
                    mode,
                    sha256,
                });
            }
        }
        for s in &t.sockets {
            // `$XDG_RUNTIME_DIR/...` names nothing where there is no
            // runtime folder (macOS): left out, as if not listed.
            if let Some(p) = layout::path_here(ctx, s, &app_dir) {
                entries.push(socket_entry(tenant, s, &p));
            }
        }
        for c in &t.config {
            entries.push(config_entry(tenant, c, &expand(c)));
        }
        for s in t.system_here(&ctx.os) {
            entries.push(system_entry(tenant, s, Path::new(s)));
        }
    }
    Ok(entries)
}

fn snapshots_dir(ctx: &Ctx) -> PathBuf {
    ctx.klug_home.join("snapshots")
}

fn check_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        && !name.starts_with('.');
    if ok {
        Ok(())
    } else {
        Err(format!(
            "snapshot name {name:?}: use letters, digits, '-', '_' and '.'"
        ))
    }
}

/// Counts per kind, in a fixed order.
pub fn counts(entries: &[Entry]) -> Vec<(&'static str, usize)> {
    let kinds = [
        "binary", "app", "agent", "systemd", "socket", "file", "dir", "keychain",
    ];
    kinds
        .iter()
        .map(|k| (*k, entries.iter().filter(|e| e.kind() == *k).count()))
        .filter(|(_, n)| *n > 0)
        .collect()
}

pub fn snapshot(ctx: &Ctx, out: &mut dyn Write, name: Option<&str>) -> Result<i32> {
    let name = name
        .map(str::to_string)
        .unwrap_or_else(|| format!("before-{}", crate::util::local_date()));
    write(ctx, out, &name, None)?;
    Ok(0)
}

/// Whether a snapshot of that name is on file.
pub fn exists(ctx: &Ctx, name: &str) -> bool {
    snapshots_dir(ctx).join(format!("{name}.json")).is_file()
}

/// Takes the surface and saves it as `name`, printing a summary line.
/// `during_run`: the run taking it (migrate), whose installs come after it.
pub fn write(ctx: &Ctx, out: &mut dyn Write, name: &str, during_run: Option<i64>) -> Result<()> {
    let w = |e: std::io::Error| e.to_string();
    let now = now_secs();
    check_name(name)?;
    let m = Manifest::load(&ctx.repo)?;
    let reg = Registry::open_read(&ctx.klug_home)?;
    let entries = take(ctx, &m, &reg)?;
    let since_run = match during_run {
        Some(r) => r,
        None => reg.last_run()? + 1,
    };
    let snap = Snapshot {
        name: name.to_string(),
        created: timestamp(now),
        since_run: Some(since_run),
        host: hostname(),
        os: ctx.os.clone(),
        entries,
    };
    let dir = snapshots_dir(ctx);
    private_dir(&ctx.klug_home)?;
    private_dir(&dir)?;
    let file = dir.join(format!("{name}.json"));
    let json = serde_json::to_string_pretty(&snap).map_err(|e| e.to_string())?;
    crate::util::write_private(&file, json.as_bytes())?;
    let summary: Vec<String> = counts(&snap.entries)
        .iter()
        .map(|(k, n)| format!("{n} {k}"))
        .collect();
    writeln!(
        out,
        "snapshot {name}: {} entries ({}), {} bytes, {}",
        snap.entries.len(),
        summary.join(", "),
        json.len(),
        tilde(&file, &ctx.home)
    )
    .map_err(w)?;
    Ok(())
}

/// The newest snapshot's name.
fn newest(ctx: &Ctx) -> Result<String> {
    let dir = snapshots_dir(ctx);
    let rd =
        std::fs::read_dir(&dir).map_err(|_| "no snapshots yet: run `klug snapshot`".to_string())?;
    rd.flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .max()
        .and_then(|(_, p)| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .ok_or_else(|| "no snapshots yet: run `klug snapshot`".to_string())
}

#[derive(Default)]
struct Diff {
    failures: Vec<String>,
    expected: Vec<String>,
}

fn opt(v: &Option<String>) -> &str {
    v.as_deref().unwrap_or("none")
}

fn short(h: &Option<String>) -> String {
    h.as_deref()
        .map(|h| h[..h.len().min(12)].to_string())
        .unwrap_or_else(|| "none".to_string())
}

/// Compares one entry. Gone is a failure; appeared is noted. `relaxed`:
/// klug itself installed this tenant since the snapshot, so a new version
/// and a rewritten LaunchAgent are expected.
fn compare(before: &Entry, now: &Entry, relaxed: bool, moved: bool, x: &Expect, d: &mut Diff) {
    let key = before.key();
    let converted = x
        .converted
        .get(before.tenant())
        .map(Vec::as_slice)
        .unwrap_or_default();
    let (fails, expect) = changes_with(before, now, relaxed, moved, converted);
    d.failures
        .extend(fails.into_iter().map(|f| format!("{key}: {f}")));
    d.expected
        .extend(expect.into_iter().map(|e| format!("{key}: {e}")));
}

/// Existence first: gone fails, appeared is expected. True when it differs.
fn existence(e0: bool, e1: bool, fails: &mut Vec<String>, expect: &mut Vec<String>) -> bool {
    if e0 == e1 {
        return false;
    }
    if e0 {
        fails.push("missing".to_string());
    } else {
        expect.push("appeared".to_string());
    }
    true
}

/// The app a link's target is the executable of (`Tatami.app` for
/// `/Applications/Tatami.app/Contents/MacOS/tatamid`); None for any other.
fn app_of_link(target: &str) -> Option<String> {
    let (before, exe) = target.rsplit_once("/Contents/MacOS/")?;
    let app = before.rsplit('/').next()?;
    (app.ends_with(".app") && app.len() > 4 && !exe.is_empty() && !exe.contains('/'))
        .then(|| app.to_string())
}

/// (failures, expected differences) between two states of one entry.
/// Whether mode `new` grants nothing `old` didn't (`0644` -> `0600`).
fn tighter(old: &Option<String>, new: &Option<String>) -> bool {
    let bits = |m: &Option<String>| m.as_deref().and_then(|m| u32::from_str_radix(m, 8).ok());
    matches!((bits(old), bits(new)), (Some(o), Some(n)) if n & !o == 0)
}

/// The stem of an installer's pre-upgrade copy (`state.db.pre-3.9.0` ->
/// `state.db`), which the installers rotate: an upgrade writes
/// `<stem>.pre-<new>` and deletes the oldest `<stem>.pre-*`.
fn pre_upgrade_stem(name: &str) -> Option<&str> {
    let (stem, ver) = name.rsplit_once(".pre-")?;
    (!stem.is_empty() && ver.starts_with(|c: char| c.is_ascii_digit())).then_some(stem)
}

/// `name` is a SQLite side file (`-wal`, `-shm`, `-journal`) whose
/// database is still there: SQLite makes and removes these as it writes
/// and checkpoints, so their going is no change to the data.
fn sqlite_side_of<'a>(name: &str, now: &BTreeMap<&'a str, &DirItem>) -> Option<&'a str> {
    let db = ["-wal", "-shm", "-journal"]
        .iter()
        .find_map(|s| name.strip_suffix(s))?;
    now.get_key_value(db).map(|(k, _)| *k)
}

/// `name` is gone because an installer rotated it out: a newer
/// `<stem>.pre-*` of the same stem appeared next to it.
fn rotated_out<'a>(
    name: &str,
    was: &BTreeMap<&str, &DirItem>,
    now: &BTreeMap<&'a str, &DirItem>,
) -> Option<&'a str> {
    let stem = pre_upgrade_stem(name)?;
    now.keys()
        .copied()
        .find(|n| !was.contains_key(n) && pre_upgrade_stem(n) == Some(stem))
}

/// `name` is gone because an upgrading installer kept it aside as
/// `<name>.pre-<version>` (the format moved on: Yoink 2.0.0 keeps 1.x's
/// `vault.yoink` as `vault.yoink.pre-2.0.0`): that copy is new next to it.
fn kept_aside<'a>(
    name: &str,
    was: &BTreeMap<&str, &DirItem>,
    now: &BTreeMap<&'a str, &DirItem>,
) -> Option<&'a str> {
    now.keys()
        .copied()
        .find(|n| !was.contains_key(n) && pre_upgrade_stem(n) == Some(name))
}

/// `moved`: `now` is the same thing at its new place; a tighter mode there
/// is expected (klug copies recovery.pub with mode 600). `relaxed`: klug
/// ran this tenant's installer since the snapshot, so a folder or file it
/// tightened (0755 -> 0700, 0644 -> 0600: no permission added) and a file
/// it kept aside as `<name>.pre-<version>` are expected too.
#[cfg(test)]
fn changes(before: &Entry, now: &Entry, relaxed: bool, moved: bool) -> (Vec<String>, Vec<String>) {
    changes_with(before, now, relaxed, moved, &[])
}

/// [`changes`], with the tenant's klug.toml `converted` pairs: an old file
/// gone where its installer wrote the new one is expected when relaxed.
fn changes_with(
    before: &Entry,
    now: &Entry,
    relaxed: bool,
    moved: bool,
    converted: &[(String, String)],
) -> (Vec<String>, Vec<String>) {
    let mut fails: Vec<String> = Vec::new();
    let mut expect: Vec<String> = Vec::new();
    if before.kind() != now.kind() && !(before.exists() && now.exists()) {
        // A config path that was missing (recorded as a file) and is now a
        // folder, or the other way round.
        existence(before.exists(), now.exists(), &mut fails, &mut expect);
        return (fails, expect);
    }
    match (before, now) {
        (
            Entry::Binary {
                exists: e0,
                link: l0,
                version: v0,
                size: s0,
                sha256: h0,
                signature: g0,
                ..
            },
            Entry::Binary {
                exists: e1,
                link: l1,
                version: v1,
                size: s1,
                sha256: h1,
                signature: g1,
                ..
            },
        ) => {
            if existence(*e0, *e1, &mut fails, &mut expect) {
                return (fails, expect);
            }
            if l0 != l1 {
                let what = format!("link {} -> {}", opt(l0), opt(l1));
                match (l0, l1.as_deref().and_then(app_of_link)) {
                    // Tatami 1.10.0: ~/.local/bin/tatamid, a bare binary,
                    // becomes a link into Tatami.app (the work Mac's and the
                    // home Mac's first update after it). Expected only after
                    // klug ran its installer.
                    (None, Some(app)) if relaxed => {
                        expect.push(format!("{what} (its installer moved it into {app})"))
                    }
                    // The app's folder changed (/Applications to
                    // ~/Applications): the same app, elsewhere.
                    (Some(old), Some(app))
                        if relaxed && app_of_link(old).as_deref() == Some(app.as_str()) =>
                    {
                        expect.push(format!("{what} (its installer moved {app})"))
                    }
                    _ => fails.push(what),
                }
            }
            if v0 != v1 {
                let what = format!("version {} -> {}", opt(v0), opt(v1));
                if relaxed {
                    expect.push(format!("{what} (installed by klug)"));
                } else {
                    fails.push(what);
                }
            }
            if h0 != h1 {
                expect.push(format!("sha256 {} -> {}", short(h0), short(h1)));
            }
            if s0 != s1 {
                expect.push(format!("size {} -> {}", s0.unwrap_or(0), s1.unwrap_or(0)));
            }
            if g0 != g1 {
                expect.push(format!("signature {} -> {}", opt(g0), opt(g1)));
            }
        }
        (
            Entry::App {
                exists: e0,
                version: v0,
                signature: g0,
                ..
            },
            Entry::App {
                exists: e1,
                version: v1,
                signature: g1,
                ..
            },
        ) => {
            if existence(*e0, *e1, &mut fails, &mut expect) {
                return (fails, expect);
            }
            if v0 != v1 {
                let what = format!("version {} -> {}", opt(v0), opt(v1));
                if relaxed {
                    expect.push(format!("{what} (installed by klug)"));
                } else {
                    fails.push(what);
                }
            }
            if g0 != g1 {
                expect.push(format!("signature {} -> {}", opt(g0), opt(g1)));
            }
        }
        (
            Entry::Agent {
                exists: e0,
                mode: m0,
                sha256: h0,
                ..
            },
            Entry::Agent {
                exists: e1,
                mode: m1,
                sha256: h1,
                ..
            },
        ) if relaxed => {
            // The installer rewrites its own plist (the log path moves).
            if existence(*e0, *e1, &mut fails, &mut expect) {
                return (fails, expect);
            }
            if m0 != m1 {
                let what = format!("mode {} -> {}", opt(m0), opt(m1));
                if moved && tighter(m0, m1) {
                    expect.push(what);
                } else {
                    fails.push(what);
                }
            }
            if h0 != h1 {
                expect.push(format!(
                    "rewritten by its installer (sha256 {} -> {})",
                    short(h0),
                    short(h1)
                ));
            }
        }
        (
            Entry::Agent {
                exists: e0,
                mode: m0,
                sha256: h0,
                ..
            },
            Entry::Agent {
                exists: e1,
                mode: m1,
                sha256: h1,
                ..
            },
        )
        | (
            Entry::Systemd {
                exists: e0,
                mode: m0,
                sha256: h0,
                ..
            },
            Entry::Systemd {
                exists: e1,
                mode: m1,
                sha256: h1,
                ..
            },
        )
        | (
            Entry::File {
                exists: e0,
                mode: m0,
                sha256: h0,
                ..
            },
            Entry::File {
                exists: e1,
                mode: m1,
                sha256: h1,
                ..
            },
        ) => {
            if existence(*e0, *e1, &mut fails, &mut expect) {
                return (fails, expect);
            }
            if m0 != m1 {
                let what = format!("mode {} -> {}", opt(m0), opt(m1));
                if moved && tighter(m0, m1) {
                    expect.push(what);
                } else if relaxed && tighter(m0, m1) {
                    // As for a folder and the files in it: Ply's installer
                    // makes a 0644 config.toml 0600 (megabox, 2026-11-27:
                    // the one FAIL of a migrate that had gone well).
                    expect.push(format!("{what} (tightened by its installer)"));
                } else {
                    fails.push(what);
                }
            }
            if h0 != h1 {
                let what = format!("contents changed (sha256 {} -> {})", short(h0), short(h1));
                if relaxed {
                    // As for the files in its folder: an upgrade may rewrite
                    // the product's config (work Mac, 2026-12-02: Pluck
                    // 3.33.2 -> 3.38.4 added keys to config.json, the one
                    // FAIL of an update that had gone well).
                    expect.push(format!("{what} (rewritten by its upgrade)"));
                } else {
                    fails.push(what);
                }
            }
        }
        (Entry::Socket { exists: e0, .. }, Entry::Socket { exists: e1, .. })
        | (Entry::Keychain { exists: e0, .. }, Entry::Keychain { exists: e1, .. })
        | (Entry::System { exists: e0, .. }, Entry::System { exists: e1, .. }) => {
            existence(*e0, *e1, &mut fails, &mut expect);
        }
        (
            Entry::Dir {
                exists: e0,
                mode: m0,
                items: i0,
                ..
            },
            Entry::Dir {
                exists: e1,
                mode: m1,
                items: i1,
                ..
            },
        ) => {
            if existence(*e0, *e1, &mut fails, &mut expect) {
                return (fails, expect);
            }
            if m0 != m1 {
                let what = format!("mode {} -> {}", opt(m0), opt(m1));
                if moved && tighter(m0, m1) {
                    expect.push(what);
                } else if relaxed && tighter(m0, m1) {
                    expect.push(format!("{what} (tightened by its installer)"));
                } else {
                    fails.push(what);
                }
            }
            let now: BTreeMap<&str, &DirItem> = i1.iter().map(|i| (i.name.as_str(), i)).collect();
            let was: BTreeMap<&str, &DirItem> = i0.iter().map(|i| (i.name.as_str(), i)).collect();
            for (n, a) in &was {
                match now.get(n) {
                    None => match (rotated_out(n, &was, &now), kept_aside(n, &was, &now)) {
                        (Some(newer), _) => expect.push(format!(
                            "{n} is gone (its installer rotated it out for {newer}; it is in the backup)"
                        )),
                        (None, Some(kept)) if relaxed => expect.push(format!(
                            "{n} is gone (its installer kept it as {kept})"
                        )),
                        (None, None)
                            if relaxed
                                && let Some((_, new)) = converted
                                    .iter()
                                    .find(|(old, new)| old == n && now.contains_key(new.as_str())) =>
                        {
                            expect.push(format!("{n} is gone (its installer converted it into {new})"))
                        }
                        (None, None) if let Some(db) = sqlite_side_of(n, &now) => expect.push(format!(
                            "{n} is gone (SQLite's side file of {db}, made and removed as it writes)"
                        )),
                        _ => fails.push(format!("{n} is gone")),
                    },
                    Some(b) => {
                        if a.kind != b.kind {
                            fails.push(format!("{n} was a {}, now a {}", a.kind, b.kind));
                        } else if a.mode != b.mode {
                            let what = format!("{n} mode {} -> {}", a.mode, b.mode);
                            let (m0, m1) = (Some(a.mode.clone()), Some(b.mode.clone()));
                            if relaxed && tighter(&m0, &m1) {
                                expect.push(format!("{what} (tightened by its installer)"));
                            } else {
                                fails.push(what);
                            }
                        } else if a.size != b.size {
                            expect.push(format!(
                                "{n} size {} -> {}",
                                a.size.unwrap_or(0),
                                b.size.unwrap_or(0)
                            ));
                        }
                    }
                }
            }
            for n in now.keys() {
                if !was.contains_key(n) {
                    expect.push(format!("{n} is new"));
                }
            }
        }
        _ => fails.push(format!("is now a {}", now.kind())),
    }
    (fails, expect)
}

/// What verify accepts besides rebuilt binaries and new signatures.
#[derive(Default)]
pub struct Expect {
    /// Before-entry key -> the same thing at its new place (`klug migrate`
    /// moved it): gone from the old path and there at the new one is a move.
    pub moved: BTreeMap<String, Entry>,
    /// Tenants klug installed since the snapshot: version changes and
    /// rewritten LaunchAgents are expected.
    pub upgraded: BTreeSet<String>,
    /// Per tenant, klug.toml's `converted` (old file, the file its
    /// installer converts it into).
    pub converted: BTreeMap<String, Vec<(String, String)>>,
}

/// Diffs two surfaces: failures and expected differences.
fn diff(before: &[Entry], now: &[Entry], x: &Expect) -> Diff {
    let mut d = Diff::default();
    let now_by: BTreeMap<String, &Entry> = now.iter().map(|e| (e.match_key(), e)).collect();
    let before_keys: BTreeSet<String> = before.iter().map(|e| e.match_key()).collect();
    for b in before {
        let key = b.key();
        let relaxed = x.upgraded.contains(b.tenant());
        let here = now_by.get(&b.match_key()).copied();
        let moved = x
            .moved
            .get(&b.match_key())
            .filter(|mv| b.exists() && mv.exists() && !here.is_some_and(Entry::exists));
        if let Some(mv) = moved {
            d.expected.push(format!(
                "{key}: moved to {}",
                mv.moveable_path().unwrap_or("?")
            ));
            compare(b, mv, relaxed, true, x, &mut d);
            continue;
        }
        match here {
            Some(n) => compare(b, n, relaxed, false, x, &mut d),
            None => d.failures.push(format!(
                "{key}: no longer checked (klug.toml or selection changed)"
            )),
        }
    }
    for n in now {
        if !before_keys.contains(&n.match_key()) {
            d.expected.push(format!(
                "{}: not in the snapshot (new in klug.toml)",
                n.key()
            ));
        }
    }
    d
}

/// For each socket, file or folder in `before` that sits under an old
/// product folder, the same thing at its new place now.
fn moved_entries(
    ctx: &Ctx,
    m: &Manifest,
    reg: &Registry,
    before: &[Entry],
) -> BTreeMap<String, Entry> {
    let moves = layout::moves(ctx, m);
    let (app_dir, _) = layout::app_dir(ctx, m, reg);
    let mut v = BTreeMap::new();
    for b in before {
        let Some(shown) = b.moveable_path() else {
            continue;
        };
        let real = layout::path(ctx, shown, &app_dir);
        let Some(target) = moves.iter().find_map(|(old, new)| {
            real.strip_prefix(old).ok().map(|rest| {
                if rest.as_os_str().is_empty() {
                    new.clone()
                } else {
                    new.join(rest)
                }
            })
        }) else {
            continue;
        };
        let shown_new = tilde(&target, &ctx.home);
        let e = match b {
            Entry::Socket { tenant, .. } => socket_entry(tenant, &shown_new, &target),
            _ => config_entry(b.tenant(), &shown_new, &target),
        };
        v.insert(b.match_key(), e);
    }
    v
}

pub fn verify(ctx: &Ctx, out: &mut dyn Write, name: Option<&str>) -> Result<i32> {
    let w = |e: std::io::Error| e.to_string();
    let name = match name {
        Some(n) => n.to_string(),
        None => newest(ctx)?,
    };
    check_name(&name)?;
    let file = snapshots_dir(ctx).join(format!("{name}.json"));
    let text = std::fs::read_to_string(&file).map_err(|e| format!("snapshot {name}: {e}"))?;
    let snap: Snapshot =
        serde_json::from_str(&text).map_err(|e| format!("snapshot {name}: {e}"))?;
    let m = Manifest::load(&ctx.repo)?;
    let reg = Registry::open_read(&ctx.klug_home)?;
    let now = take(ctx, &m, &reg)?;
    let x = Expect {
        moved: moved_entries(ctx, &m, &reg, &snap.entries),
        upgraded: match snap.since_run {
            Some(r) => reg.installed_since(r)?,
            None => BTreeSet::new(),
        },
        converted: m
            .tenant
            .iter()
            .filter(|(_, t)| !t.converted.is_empty())
            .map(|(n, t)| (n.clone(), t.converted.clone()))
            .collect(),
    };
    let d = diff(&snap.entries, &now, &x);
    for e in &d.expected {
        writeln!(out, "  expected  {e}").map_err(w)?;
    }
    for f in &d.failures {
        writeln!(out, "  FAIL      {f}").map_err(w)?;
    }
    writeln!(
        out,
        "verify {name} (taken {}): {} entries, {} failures, {} expected differences",
        snap.created,
        snap.entries.len(),
        d.failures.len(),
        d.expected.len()
    )
    .map_err(w)?;
    Ok(if d.failures.is_empty() { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pre_upgrade_copies_have_a_stem() {
        assert_eq!(pre_upgrade_stem("state.db.pre-3.9.0"), Some("state.db"));
        assert_eq!(pre_upgrade_stem("kludge.db.pre-8.4.0"), Some("kludge.db"));
        assert_eq!(pre_upgrade_stem("config.toml.bak-pre-dracula"), None);
        assert_eq!(pre_upgrade_stem("state.db"), None);
        assert_eq!(pre_upgrade_stem(".pre-1.0"), None);
    }

    fn item(name: &str) -> DirItem {
        DirItem {
            name: name.to_string(),
            kind: "file".to_string(),
            mode: "600".to_string(),
            size: Some(1),
        }
    }

    #[test]
    fn a_rotated_pre_upgrade_copy_is_expected_and_any_other_loss_fails() {
        let before = [
            item("state.db"),
            item("state.db.pre-3.9.0"),
            item("state.db.pre-3.10.0"),
            item("notes.txt"),
        ];
        let after = [
            item("state.db"),
            item("state.db.pre-3.10.0"),
            item("state.db.pre-3.12.0"),
        ];
        let was: BTreeMap<&str, &DirItem> = before.iter().map(|i| (i.name.as_str(), i)).collect();
        let now: BTreeMap<&str, &DirItem> = after.iter().map(|i| (i.name.as_str(), i)).collect();
        assert_eq!(
            rotated_out("state.db.pre-3.9.0", &was, &now),
            Some("state.db.pre-3.12.0")
        );
        assert_eq!(rotated_out("notes.txt", &was, &now), None);
        // Without a newer copy, a lost pre-upgrade copy still fails.
        let after = [item("state.db"), item("state.db.pre-3.10.0")];
        let now: BTreeMap<&str, &DirItem> = after.iter().map(|i| (i.name.as_str(), i)).collect();
        assert_eq!(rotated_out("state.db.pre-3.9.0", &was, &now), None);
    }

    fn file(name: &str, mode: &str) -> DirItem {
        DirItem {
            mode: mode.to_string(),
            ..item(name)
        }
    }

    /// A config file on its own (not through its folder): a mode its
    /// installer tightened is expected when klug ran the installer, and a
    /// failure otherwise; a loosened one fails either way.
    #[test]
    fn a_config_file_its_installer_tightened_is_expected() {
        let f = |mode: &str| Entry::File {
            tenant: "ply".to_string(),
            path: "~/.ply/config.toml".to_string(),
            exists: true,
            mode: Some(mode.to_string()),
            sha256: Some("aa".to_string()),
        };
        let (fails, expect) = changes(&f("0644"), &f("0600"), true, false);
        assert!(fails.is_empty(), "{fails:?}");
        assert_eq!(
            expect,
            vec!["mode 0644 -> 0600 (tightened by its installer)"]
        );
        let (fails, _) = changes(&f("0644"), &f("0600"), false, false);
        assert_eq!(fails, vec!["mode 0644 -> 0600"]);
        let (fails, _) = changes(&f("0600"), &f("0644"), true, false);
        assert_eq!(fails, vec!["mode 0600 -> 0644"]);
    }

    /// An upgrade may rewrite its product's config file; with no upgrade
    /// in the run a changed config is still a failure.
    #[test]
    fn a_config_file_its_upgrade_rewrote_is_expected() {
        let f = |sha: &str| Entry::File {
            tenant: "pluck".to_string(),
            path: "~/.pluck/config.json".to_string(),
            exists: true,
            mode: Some("0600".to_string()),
            sha256: Some(sha.to_string()),
        };
        let (fails, expect) = changes(&f("aa"), &f("bb"), true, false);
        assert!(fails.is_empty(), "{fails:?}");
        assert_eq!(
            expect,
            vec!["contents changed (sha256 aa -> bb) (rewritten by its upgrade)"]
        );
        let (fails, expect) = changes(&f("aa"), &f("bb"), false, false);
        assert_eq!(fails, vec!["contents changed (sha256 aa -> bb)"]);
        assert!(expect.is_empty());
    }

    /// Tatami 1.9.0 -> 1.10.0 through `klug update`: ~/.local/bin/tatamid
    /// was a file and is a link into Tatami.app. Expected after klug ran
    /// the installer; a link appearing otherwise, a link into something
    /// that is not an app, or a link going away still fails.
    #[test]
    fn a_bare_binary_that_became_a_link_into_its_app_is_expected() {
        let b = |link: Option<&str>, version: &str, sha: &str| Entry::Binary {
            tenant: "tatami".to_string(),
            path: "~/.local/bin/tatamid".to_string(),
            exists: true,
            link: link.map(str::to_string),
            version: Some(version.to_string()),
            size: Some(1),
            sha256: Some(sha.to_string()),
            signature: Some("klugutils-codesign".to_string()),
        };
        let app = "/Applications/Tatami.app/Contents/MacOS/tatamid";
        let bare = b(None, "1.9.0", "aa");
        let linked = b(Some(app), "1.10.0", "bb");
        let (fails, expect) = changes(&bare, &linked, true, false);
        assert!(fails.is_empty(), "{fails:?}");
        assert!(
            expect.contains(&format!(
                "link none -> {app} (its installer moved it into Tatami.app)"
            )),
            "{expect:?}"
        );
        assert!(
            expect.contains(&"version 1.9.0 -> 1.10.0 (installed by klug)".to_string()),
            "{expect:?}"
        );
        // The app's folder moved: still expected.
        let home = b(
            Some("/Users/u/Applications/Tatami.app/Contents/MacOS/tatamid"),
            "1.10.0",
            "bb",
        );
        let (fails, _) = changes(&linked, &home, true, false);
        assert!(fails.is_empty(), "{fails:?}");
        // Not after a klug install, into no app, or back to a file: fails.
        let (fails, _) = changes(&bare, &linked, false, false);
        assert!(
            fails.iter().any(|f| f.starts_with("link none -> ")),
            "{fails:?}"
        );
        let elsewhere = b(Some("/tmp/tatamid"), "1.10.0", "bb");
        let (fails, _) = changes(&bare, &elsewhere, true, false);
        assert_eq!(fails, vec!["link none -> /tmp/tatamid"]);
        let (fails, _) = changes(&linked, &bare, true, false);
        assert_eq!(fails, vec![format!("link {app} -> none")]);
        assert_eq!(app_of_link(app).as_deref(), Some("Tatami.app"));
        assert_eq!(app_of_link("/x/.app/Contents/MacOS/t"), None);
        assert_eq!(app_of_link("/x/T.app/Contents/MacOS/"), None);
    }

    fn dir(mode: &str, items: Vec<DirItem>) -> Entry {
        Entry::Dir {
            tenant: "yoink".to_string(),
            path: "$KLUG_HOME/data/yoink".to_string(),
            exists: true,
            mode: Some(mode.to_string()),
            items,
        }
    }

    /// Ply 2.1.0 -> 3.x on Linux: 2.x's plaintext state.redb becomes the
    /// encrypted state.db and is gone. Expected only for a `converted` pair
    /// whose new file is there, after klug ran the installer.
    #[test]
    fn a_converted_file_is_expected_only_with_its_successor_and_the_installer() {
        let before = dir(
            "0700",
            vec![file("state.redb", "644"), file("notes", "600")],
        );
        let after = dir("0700", vec![file("state.db", "600"), file("notes", "600")]);
        let conv = [("state.redb".to_string(), "state.db".to_string())];
        let (fails, expect) = changes_with(&before, &after, true, false, &conv);
        assert!(fails.is_empty(), "{fails:?}");
        assert!(
            expect.contains(
                &"state.redb is gone (its installer converted it into state.db)".to_string()
            ),
            "{expect:?}"
        );
        // Not run by klug, no pair, or no successor: a loss.
        let (fails, _) = changes_with(&before, &after, false, false, &conv);
        assert_eq!(fails, ["state.redb is gone"]);
        let (fails, _) = changes_with(&before, &after, true, false, &[]);
        assert_eq!(fails, ["state.redb is gone"]);
        let lost = dir("0700", vec![file("notes", "600")]);
        let (fails, _) = changes_with(&before, &lost, true, false, &conv);
        assert_eq!(fails, ["state.redb is gone"]);
    }

    /// Kludge's store after a checkpoint: kludge.db-wal and -shm are gone
    /// while kludge.db stays. Expected; the database itself gone is a loss.
    #[test]
    fn a_sqlite_side_file_is_expected_to_go_only_while_its_database_stays() {
        let before = dir(
            "0700",
            vec![
                file("kludge.db", "600"),
                file("kludge.db-wal", "600"),
                file("kludge.db-shm", "600"),
            ],
        );
        let after = dir("0700", vec![file("kludge.db", "600")]);
        let (fails, expect) = changes_with(&before, &after, false, false, &[]);
        assert!(fails.is_empty(), "{fails:?}");
        assert_eq!(expect.len(), 2, "{expect:?}");
        let gone = dir("0700", vec![]);
        let (fails, _) = changes_with(&before, &gone, false, false, &[]);
        assert_eq!(fails.len(), 3, "{fails:?}");
    }

    /// Yoink 2.0.0 through `klug update`: 1.x's vault.yoink kept as
    /// vault.yoink.pre-2.0.0, the folder 0755 -> 0700 and the .bak 0644 ->
    /// 0600. Expected when klug ran the installer; failures otherwise, and
    /// a loosened mode or a plain loss fails either way.
    #[test]
    fn an_upgrade_that_keeps_the_old_format_aside_and_tightens_modes_is_expected() {
        let before = dir(
            "0755",
            vec![
                file("vault.yoink", "644"),
                file("vault.yoink.bak", "644"),
                file("notes.txt", "644"),
            ],
        );
        let after = dir(
            "0700",
            vec![
                file("vault.db", "600"),
                file("vault.key", "600"),
                file("vault.yoink.pre-2.0.0", "600"),
                file("vault.yoink.bak", "600"),
                file("notes.txt", "644"),
            ],
        );
        let (fails, expect) = changes(&before, &after, true, false);
        assert!(fails.is_empty(), "{fails:?}");
        assert!(expect.contains(&"mode 0755 -> 0700 (tightened by its installer)".to_string()));
        assert!(expect.contains(
            &"vault.yoink is gone (its installer kept it as vault.yoink.pre-2.0.0)".to_string()
        ));
        assert!(
            expect.contains(
                &"vault.yoink.bak mode 644 -> 600 (tightened by its installer)".to_string()
            )
        );
        // klug did not install it: the same changes fail.
        let (fails, _) = changes(&before, &after, false, false);
        assert_eq!(fails.len(), 3, "{fails:?}");
        // A loosened mode, and a file gone with no copy kept, fail anyway.
        let worse = dir(
            "0777",
            vec![
                file("vault.yoink.pre-2.0.0", "600"),
                file("vault.yoink.bak", "666"),
            ],
        );
        let (fails, _) = changes(&before, &worse, true, false);
        assert!(
            fails.contains(&"mode 0755 -> 0777".to_string()),
            "{fails:?}"
        );
        assert!(
            fails.contains(&"vault.yoink.bak mode 644 -> 666".to_string()),
            "{fails:?}"
        );
        assert!(
            fails.contains(&"notes.txt is gone".to_string()),
            "{fails:?}"
        );
        // A .pre-<version> copy that was already there explains nothing.
        let was_kept = dir(
            "0755",
            vec![
                file("vault.yoink", "644"),
                file("vault.yoink.pre-2.0.0", "600"),
            ],
        );
        let lost = dir("0755", vec![file("vault.yoink.pre-2.0.0", "600")]);
        let (fails, _) = changes(&was_kept, &lost, true, false);
        assert_eq!(fails, ["vault.yoink is gone"]);
    }
}
