//! Whether a Python app loads a Rust extension (pyo3 / maturin), so a
//! debug launch can offer a native debugger (lldb) on the Python
//! process beside debugpy (7.4.0).
//!
//! Pure filesystem and read only: no build, no subprocess, nothing
//! written, every read bounded. What counts as a **pyo3 crate** (a
//! folder, [`crate_of`]): its `Cargo.toml` has `pyo3` as a dependency
//! (`[dependencies]`, `[target.….dependencies]` or `[dependencies.pyo3]`;
//! `[workspace.dependencies]` alone is not a crate that uses it), or its
//! `pyproject.toml` builds with `build-backend = "maturin"`, the crate
//! then being the folder `[tool.maturin] manifest-path` names, else the
//! first of the folder itself, its `rust/` and its `native/` that has a
//! `Cargo.toml`.
//!
//! Where one is found ([`detect`]), in order:
//! - **venv**: the app's venv's `site-packages` (`lib/python3*/` and
//!   `Lib/`): each `*.dist-info/direct_url.json` whose `url` is
//!   `file://<dir>` with `<dir>` a pyo3 crate (`maturin develop`, `uv pip
//!   install -e`, `uv sync` of a workspace member all write one), its
//!   modules the `.so` / `.pyd` / `.dylib` its `RECORD` lists; and each
//!   `*.pth` line that is a directory (not `import …`) that is, or whose
//!   parent or grandparent is, a pyo3 crate (maturin's editable `.pth`
//!   points at the Python folder inside the crate), its modules the
//!   `.so` / `.pyd` in that directory and one level below. At most
//!   [`MAX_DIST_INFO`] dist-infos and [`MAX_PTH`] `.pth` files.
//! - **app**: the app's folder or the project root is a pyo3 crate; its
//!   modules the `.so` / `.pyd` under its `python/` (three levels).
//!
//! Every crate found, deduplicated, as canonical absolute paths.
//! [`Symbols`] are read from the first module (no external tool).

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::model::{App, NativeDebug};

/// The most `*.dist-info` folders read in one site-packages.
pub const MAX_DIST_INFO: usize = 500;
/// The most `*.pth` files read in one site-packages.
pub const MAX_PTH: usize = 200;
/// `direct_url.json`, a `.pth`: read only when this small.
const SMALL: u64 = 64 * 1024;
/// A `RECORD`, a `Cargo.toml`, a `pyproject.toml`: read only when this
/// small.
const MANIFEST_MAX: u64 = 1024 * 1024;
/// A Mach-O file scanned whole (no load commands to go by) only up to
/// this size; bigger is `unknown`.
const SCAN_MAX: u64 = 256 * 1024 * 1024;
/// Section headers, a section-name table, load commands: read only up
/// to this size.
const TABLE_MAX: u64 = 16 * 1024 * 1024;

/// Whether the extension was built with debug info.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Symbols {
    Yes,
    No,
    Unknown,
}

impl Symbols {
    pub fn as_str(self) -> &'static str {
        match self {
            Symbols::Yes => "yes",
            Symbols::No => "no",
            Symbols::Unknown => "unknown",
        }
    }
}

/// What found it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeBy {
    /// Installed in the app's venv.
    Venv,
    /// The app's folder or the project root is the crate.
    App,
    /// Nothing found; the app's setting is `on`.
    Setting,
}

impl NativeBy {
    pub fn as_str(self) -> &'static str {
        match self {
            NativeBy::Venv => "venv",
            NativeBy::App => "app",
            NativeBy::Setting => "setting",
        }
    }
}

/// A Rust extension an app's Python loads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Native {
    /// The crate folders (the folder holding the `Cargo.toml`).
    pub crates: Vec<PathBuf>,
    /// The built modules (`.so` / `.pyd` / `.dylib`) found.
    pub modules: Vec<PathBuf>,
    pub symbols: Symbols,
    pub by: NativeBy,
}

impl Native {
    /// `{"crates","modules","symbols","by"}`: `issei list --json`'s and
    /// `app set --json`'s `native`, and `debug_ready`'s without its
    /// `python_pid`.
    pub fn json(&self) -> Value {
        json!({
            "crates": self.crates,
            "modules": self.modules,
            "symbols": self.symbols.as_str(),
            "by": self.by.as_str(),
        })
    }
}

/// `debug_ready`'s `native`: the extension and the pid of the Python
/// interpreter that runs the program, when it was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DebugNative {
    pub python_pid: Option<u32>,
    pub native: Native,
}

impl DebugNative {
    pub fn json(&self) -> Value {
        let mut v = self.native.json();
        v["python_pid"] = json!(self.python_pid);
        v
    }
}

/// The Rust extension(s) of an app whose venv is `venv` (when it has
/// one), whose folder is `app_dir`, in the project at `root`; `None`
/// when there is none.
pub fn detect(venv: Option<&Path>, app_dir: &Path, root: &Path) -> Option<Native> {
    let mut crates: Vec<PathBuf> = Vec::new();
    let mut modules: Vec<PathBuf> = Vec::new();
    if let Some(v) = venv {
        for sp in site_packages(v) {
            from_site_packages(&sp, &mut crates, &mut modules);
        }
    }
    let by = if crates.is_empty() {
        NativeBy::App
    } else {
        NativeBy::Venv
    };
    let mut dirs = vec![app_dir];
    if root != app_dir {
        dirs.push(root);
    }
    for d in dirs {
        if let Some(c) = crate_of(d) {
            let python = c.join("python");
            let found = canon(&c);
            if !crates.contains(&found) {
                crates.push(found);
                if python.is_dir() {
                    modules_under(&python, 3, &mut modules);
                }
            }
        }
    }
    if crates.is_empty() {
        return None;
    }
    let symbols = modules
        .first()
        .map(|m| symbols_of(m))
        .unwrap_or(Symbols::Unknown);
    Some(Native {
        crates,
        modules,
        symbols,
        by,
    })
}

/// [`detect`] under the app's *native debug* setting: `off` never,
/// `on` always (nothing found: no crates, `by: setting`, symbols
/// unknown), `auto` what is found.
pub fn with_setting(
    setting: NativeDebug,
    venv: Option<&Path>,
    app_dir: &Path,
    root: &Path,
) -> Option<Native> {
    match setting {
        NativeDebug::Off => None,
        NativeDebug::Auto => detect(venv, app_dir, root),
        NativeDebug::On => Some(detect(venv, app_dir, root).unwrap_or(Native {
            crates: Vec::new(),
            modules: Vec::new(),
            symbols: Symbols::Unknown,
            by: NativeBy::Setting,
        })),
    }
}

/// [`with_setting`] for a stored app of the project at `root`: its
/// folder and its venv as a launch resolves it (`launch::venv`).
pub fn of_app(app: &App, root: &Path) -> Option<Native> {
    if app.native_debug == NativeDebug::Off {
        return None;
    }
    let dir = if app.dir.as_os_str().is_empty() || app.dir.as_os_str() == "." {
        root.to_path_buf()
    } else {
        root.join(&app.dir)
    };
    let venv = super::venv::resolve(app, &dir, root)
        .ok()
        .flatten()
        .map(|v| v.path);
    with_setting(app.native_debug, venv.as_deref(), &dir, root)
}

/// `issei app set`'s lines for `who` (`<slug>/<app>`): one, and a
/// second when the extension has no debug symbols.
pub fn lines(who: &str, setting: NativeDebug, native: Option<&Native>) -> Vec<String> {
    let mut out = Vec::new();
    match (setting, native) {
        (NativeDebug::Off, _) => out.push(format!("{who}: native debug off")),
        (_, Some(n)) if !n.crates.is_empty() => {
            let crates: Vec<String> = n.crates.iter().map(|c| c.display().to_string()).collect();
            out.push(format!(
                "{who}: native debug {setting}: pyo3 crate at {}, symbols: {}",
                crates.join(", "),
                n.symbols.as_str()
            ));
            if n.symbols == Symbols::No {
                out.push(format!(
                    "{who}: the extension was built without debug symbols: run maturin develop (not --release), or set [profile.release] debug = true"
                ));
            }
        }
        (NativeDebug::On, _) => out.push(format!(
            "{who}: native debug on: no Rust extension found (a native debugger still attaches)"
        )),
        (NativeDebug::Auto, _) => {
            out.push(format!("{who}: native debug auto: no Rust extension found"))
        }
    }
    out
}

/// The venv's site-packages folders: `lib/python3*/site-packages`, and
/// `Lib/site-packages` (Windows' layout).
fn site_packages(venv: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(venv.join("lib")) {
        let mut libs: Vec<PathBuf> = rd
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.starts_with("python"))
            })
            .map(|e| e.path().join("site-packages"))
            .filter(|p| p.is_dir())
            .collect();
        libs.sort();
        out.extend(libs);
    }
    let win = venv.join("Lib/site-packages");
    if win.is_dir() && !out.contains(&win) {
        out.push(win);
    }
    out
}

/// The crates installed into one site-packages, and their modules.
fn from_site_packages(sp: &Path, crates: &mut Vec<PathBuf>, modules: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(sp) else {
        return;
    };
    let mut dist_infos = Vec::new();
    let mut pths = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name();
        let Some(n) = name.to_str() else { continue };
        if n.ends_with(".dist-info") && dist_infos.len() < MAX_DIST_INFO {
            dist_infos.push(e.path());
        } else if n.ends_with(".pth") && pths.len() < MAX_PTH {
            pths.push(e.path());
        }
    }
    dist_infos.sort();
    pths.sort();
    for di in dist_infos {
        let Some(text) = read_small(&di.join("direct_url.json"), SMALL) else {
            continue;
        };
        let Some(dir) = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v.get("url").and_then(Value::as_str).and_then(file_url_path))
        else {
            continue;
        };
        let Some(c) = crate_of(&dir) else { continue };
        push_unique(crates, canon(&c));
        if let Some(record) = read_small(&di.join("RECORD"), MANIFEST_MAX) {
            for f in record_files(&record) {
                let p = sp.join(f);
                if is_module(&p) && p.is_file() {
                    push_unique(modules, canon(&p));
                }
            }
        }
    }
    for pth in pths {
        let Some(text) = read_small(&pth, SMALL) else {
            continue;
        };
        for line in text.lines() {
            let l = line.trim();
            if l.is_empty()
                || l.starts_with('#')
                || l.starts_with("import ")
                || l.starts_with("import\t")
            {
                continue;
            }
            let dir = if Path::new(l).is_absolute() {
                PathBuf::from(l)
            } else {
                sp.join(l)
            };
            if !dir.is_dir() {
                continue;
            }
            let found = [
                Some(dir.as_path()),
                dir.parent(),
                dir.parent().and_then(Path::parent),
            ]
            .into_iter()
            .flatten()
            .find_map(crate_of);
            let Some(c) = found else { continue };
            push_unique(crates, canon(&c));
            modules_under(&dir, 1, modules);
        }
    }
}

fn push_unique(v: &mut Vec<PathBuf>, p: PathBuf) {
    if !v.contains(&p) {
        v.push(p);
    }
}

fn canon(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// The file's text when it is a file no bigger than `max`.
fn read_small(p: &Path, max: u64) -> Option<String> {
    let md = std::fs::metadata(p).ok()?;
    if !md.is_file() || md.len() > max {
        return None;
    }
    std::fs::read_to_string(p).ok()
}

/// The path of a `file://` URL (`file:///abs`, `file://localhost/abs`),
/// percent-decoded; `None` for any other URL.
pub fn file_url_path(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let b = rest.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(h) = std::str::from_utf8(&b[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(h);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    Some(PathBuf::from(String::from_utf8_lossy(&out).into_owned()))
}

/// The paths a dist-info's `RECORD` lists (its first CSV field).
fn record_files(record: &str) -> Vec<String> {
    record
        .lines()
        .filter_map(|l| {
            if let Some(q) = l.strip_prefix('"') {
                // A quoted field: `""` is a quote.
                let mut s = String::new();
                let mut it = q.chars().peekable();
                while let Some(c) = it.next() {
                    if c == '"' {
                        if it.peek() == Some(&'"') {
                            it.next();
                            s.push('"');
                        } else {
                            break;
                        }
                    } else {
                        s.push(c);
                    }
                }
                Some(s)
            } else {
                l.split(',').next().map(str::to_string)
            }
        })
        .filter(|s| !s.is_empty())
        .collect()
}

/// Whether `p` is named like a built extension module.
fn is_module(p: &Path) -> bool {
    matches!(
        p.extension().and_then(|e| e.to_str()),
        Some("so" | "pyd" | "dylib")
    )
}

/// The `.so` / `.pyd` files in `dir` and up to `depth` levels below it
/// (hidden folders, `target` and `__pycache__` skipped), sorted.
fn modules_under(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if p.is_dir() {
            if depth > 0 && !name.starts_with('.') && name != "target" && name != "__pycache__" {
                modules_under(&p, depth - 1, out);
            }
        } else if matches!(p.extension().and_then(|e| e.to_str()), Some("so" | "pyd")) {
            push_unique(out, canon(&p));
        }
    }
}

/// The pyo3 crate `dir` is (the folder holding its `Cargo.toml`), when
/// it is one (see the module's doc).
pub fn crate_of(dir: &Path) -> Option<PathBuf> {
    if let Some(text) = read_small(&dir.join("Cargo.toml"), MANIFEST_MAX)
        && cargo_uses_pyo3(&text)
    {
        return Some(dir.to_path_buf());
    }
    let text = read_small(&dir.join("pyproject.toml"), MANIFEST_MAX)?;
    if !text.contains("maturin") {
        return None;
    }
    let t = text.parse::<toml::Table>().ok()?;
    let backend = t
        .get("build-system")
        .and_then(|b| b.get("build-backend"))
        .and_then(toml::Value::as_str)?;
    if backend.trim() != "maturin" {
        return None;
    }
    if let Some(mp) = t
        .get("tool")
        .and_then(|t| t.get("maturin"))
        .and_then(|m| m.get("manifest-path"))
        .and_then(toml::Value::as_str)
    {
        let p = dir.join(mp);
        if p.is_file() {
            return p.parent().map(Path::to_path_buf);
        }
    }
    ["", "rust", "native"]
        .into_iter()
        .map(|s| {
            if s.is_empty() {
                dir.to_path_buf()
            } else {
                dir.join(s)
            }
        })
        .find(|d| d.join("Cargo.toml").is_file())
}

/// Whether a `Cargo.toml`'s text has `pyo3` as a dependency of the
/// crate: a `pyo3 …` key under `[dependencies]` or
/// `[target.<cfg>.dependencies]`, or a `[dependencies.pyo3]` table.
pub fn cargo_uses_pyo3(text: &str) -> bool {
    let mut section = String::new();
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            section = t
                .trim_start_matches('[')
                .split(']')
                .next()
                .unwrap_or("")
                .trim()
                .replace(['"', '\''], "");
            if section == "dependencies.pyo3"
                || (section.starts_with("target.") && section.ends_with(".dependencies.pyo3"))
            {
                return true;
            }
            continue;
        }
        let deps = section == "dependencies"
            || (section.starts_with("target.") && section.ends_with(".dependencies"));
        if !deps {
            continue;
        }
        let key = t.trim_start_matches('"');
        if let Some(rest) = key.strip_prefix("pyo3")
            && rest
                .chars()
                .next()
                .is_some_and(|c| matches!(c, ' ' | '\t' | '=' | '.' | '"'))
        {
            return true;
        }
    }
    false
}

/// Whether the module `m` carries debug info (see the module's doc).
pub fn symbols_of(m: &Path) -> Symbols {
    if m.extension().and_then(|e| e.to_str()) == Some("pyd") {
        let stem = m
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.split('.').next())
            .unwrap_or("");
        let beside = m.with_extension("pdb");
        let short = m.with_file_name(format!("{stem}.pdb"));
        return if beside.is_file() || short.is_file() {
            Symbols::Yes
        } else {
            Symbols::Unknown
        };
    }
    let Ok(mut f) = File::open(m) else {
        return Symbols::Unknown;
    };
    let mut magic = [0u8; 4];
    if f.read_exact(&mut magic).is_err() {
        return Symbols::Unknown;
    }
    if magic == [0x7f, b'E', b'L', b'F'] {
        return elf_symbols(&mut f).unwrap_or(Symbols::Unknown);
    }
    match u32::from_be_bytes(magic) {
        0xfeed_face | 0xfeed_facf | 0xcefa_edfe | 0xcffa_edfe | 0xcafe_babe | 0xcafe_babf => {
            macho_symbols(m, &mut f)
        }
        _ => Symbols::Unknown,
    }
}

/// Read `len` bytes at `off`, when `len` is at most `max`.
fn read_at(f: &mut File, off: u64, len: u64, max: u64) -> Option<Vec<u8>> {
    if len > max {
        return None;
    }
    f.seek(SeekFrom::Start(off)).ok()?;
    let mut buf = vec![0u8; usize::try_from(len).ok()?];
    f.read_exact(&mut buf).ok()?;
    Some(buf)
}

/// Integers of either byte order out of a buffer.
#[derive(Clone, Copy)]
struct Order(bool);

impl Order {
    fn u16(self, b: &[u8], at: usize) -> Option<u64> {
        let s: [u8; 2] = b.get(at..at + 2)?.try_into().ok()?;
        Some(if self.0 {
            u16::from_le_bytes(s)
        } else {
            u16::from_be_bytes(s)
        } as u64)
    }
    fn u32(self, b: &[u8], at: usize) -> Option<u64> {
        let s: [u8; 4] = b.get(at..at + 4)?.try_into().ok()?;
        Some(if self.0 {
            u32::from_le_bytes(s)
        } else {
            u32::from_be_bytes(s)
        } as u64)
    }
    fn u64(self, b: &[u8], at: usize) -> Option<u64> {
        let s: [u8; 8] = b.get(at..at + 8)?.try_into().ok()?;
        Some(if self.0 {
            u64::from_le_bytes(s)
        } else {
            u64::from_be_bytes(s)
        })
    }
}

/// ELF: a `.debug_info` or `.zdebug_info` section is debug info; none
/// is none; `None` when the headers do not read.
fn elf_symbols(f: &mut File) -> Option<Symbols> {
    let h = read_at(f, 0, 64, 64)?;
    let is64 = match h[4] {
        1 => false,
        2 => true,
        _ => return None,
    };
    let o = match h[5] {
        1 => Order(true),
        2 => Order(false),
        _ => return None,
    };
    let (shoff, shentsize, shnum, shstrndx) = if is64 {
        (
            o.u64(&h, 0x28)?,
            o.u16(&h, 0x3a)?,
            o.u16(&h, 0x3c)?,
            o.u16(&h, 0x3e)?,
        )
    } else {
        (
            o.u32(&h, 0x20)?,
            o.u16(&h, 0x2e)?,
            o.u16(&h, 0x30)?,
            o.u16(&h, 0x32)?,
        )
    };
    let min = if is64 { 64 } else { 40 };
    if shoff == 0 || shnum == 0 || shentsize < min || shstrndx >= shnum {
        return None;
    }
    let table = read_at(f, shoff, shnum * shentsize, TABLE_MAX)?;
    let sect = |i: u64| -> Option<(u64, u64, u64)> {
        let at = usize::try_from(i * shentsize).ok()?;
        let name = o.u32(&table, at)?;
        if is64 {
            Some((name, o.u64(&table, at + 0x18)?, o.u64(&table, at + 0x20)?))
        } else {
            Some((name, o.u32(&table, at + 0x10)?, o.u32(&table, at + 0x14)?))
        }
    };
    let (_, str_off, str_size) = sect(shstrndx)?;
    let names = read_at(f, str_off, str_size, TABLE_MAX)?;
    for i in 0..shnum {
        let (n, _, _) = sect(i)?;
        let Some(rest) = names.get(usize::try_from(n).ok()?..) else {
            continue;
        };
        let name = &rest[..rest.iter().position(|b| *b == 0).unwrap_or(rest.len())];
        if name == b".debug_info" || name == b".zdebug_info" {
            return Some(Symbols::Yes);
        }
    }
    Some(Symbols::No)
}

/// What a Mach-O's load commands say: a `__DWARF` segment, and where
/// its string table is.
struct MachO {
    dwarf: bool,
    strtab: Option<(u64, u64)>,
}

/// The load commands of a Mach-O (the first architecture of a fat one).
fn macho_layout(f: &mut File) -> Option<MachO> {
    let head = read_at(f, 0, 8, 8)?;
    let be = Order(false);
    let base = match be.u32(&head, 0)? {
        0xcafe_babe => {
            let n = be.u32(&head, 4)?;
            if n == 0 || n > 64 {
                return None;
            }
            be.u32(&read_at(f, 8, 20, 20)?, 8)?
        }
        0xcafe_babf => {
            let n = be.u32(&head, 4)?;
            if n == 0 || n > 64 {
                return None;
            }
            be.u64(&read_at(f, 8, 32, 32)?, 8)?
        }
        _ => 0,
    };
    let h = read_at(f, base, 32, 32)?;
    let (o, hdr) = match (Order(true).u32(&h, 0)?, be.u32(&h, 0)?) {
        (0xfeed_face, _) => (Order(true), 28),
        (0xfeed_facf, _) => (Order(true), 32),
        (_, 0xfeed_face) => (be, 28),
        (_, 0xfeed_facf) => (be, 32),
        _ => return None,
    };
    let ncmds = o.u32(&h, 16)?;
    let size = o.u32(&h, 20)?;
    let cmds = read_at(f, base + hdr, size, TABLE_MAX)?;
    let mut out = MachO {
        dwarf: false,
        strtab: None,
    };
    let mut at = 0usize;
    for _ in 0..ncmds {
        let cmd = o.u32(&cmds, at)?;
        let len = usize::try_from(o.u32(&cmds, at + 4)?).ok()?;
        if len < 8 {
            return None;
        }
        match cmd {
            // LC_SEGMENT, LC_SEGMENT_64: the segment's name.
            0x1 | 0x19 => {
                let name = cmds.get(at + 8..at + 24)?;
                let name = &name[..name.iter().position(|b| *b == 0).unwrap_or(16)];
                if name == b"__DWARF" {
                    out.dwarf = true;
                }
            }
            // LC_SYMTAB: the string table.
            0x2 => {
                let stroff = o.u32(&cmds, at + 16)?;
                let strsize = o.u32(&cmds, at + 20)?;
                out.strtab = Some((base + stroff, strsize));
            }
            _ => {}
        }
        at += len;
    }
    Some(out)
}

/// Mach-O: a `.dSYM` beside it, or a `__DWARF` segment, is debug info;
/// else the debug map's object files (`….rcgu.o`) decide: there, yes;
/// gone, no; none named, no.
fn macho_symbols(m: &Path, f: &mut File) -> Symbols {
    let mut dsym = m.as_os_str().to_os_string();
    dsym.push(".dSYM");
    if Path::new(&dsym).is_dir() {
        return Symbols::Yes;
    }
    match macho_layout(f) {
        Some(MachO { dwarf: true, .. }) => Symbols::Yes,
        Some(MachO {
            strtab: Some((off, size)),
            ..
        }) => match read_at(f, off, size, SCAN_MAX) {
            Some(strings) => debug_map(&strings),
            None => Symbols::Unknown,
        },
        Some(MachO { strtab: None, .. }) => Symbols::No,
        None => {
            // Odd load commands: the whole file, when not too big.
            let len = f.metadata().map(|m| m.len()).unwrap_or(u64::MAX);
            match read_at(f, 0, len, SCAN_MAX) {
                Some(all) if find(&all, b"__DWARF\0").is_some() => Symbols::Yes,
                Some(all) => debug_map(&all),
                None => Symbols::Unknown,
            }
        }
    }
}

/// The first `….rcgu.o` path in `bytes` (NUL-terminated strings): it
/// exists, yes; it is gone, no; none, no.
fn debug_map(bytes: &[u8]) -> Symbols {
    const OBJ: &[u8] = b".rcgu.o\0";
    let Some(at) = find(bytes, OBJ) else {
        return Symbols::No;
    };
    let end = at + OBJ.len() - 1;
    let start = bytes[..at]
        .iter()
        .rposition(|b| *b == 0)
        .map(|i| i + 1)
        .unwrap_or(0);
    match std::str::from_utf8(&bytes[start..end]) {
        Ok(p) if Path::new(p).is_file() => Symbols::Yes,
        _ => Symbols::No,
    }
}

/// Where `needle` first occurs in `hay`.
fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

/// The pid of the Python interpreter running the program of the process
/// group led by `leader`, from `ps -A -o pid=,ppid=,command=` text: the
/// leader and its descendants breadth first, the first (shallowest)
/// whose command is Python (its program's name starts with `python` /
/// `Python`, or a shell running a script so named) and is not debugpy's
/// adapter or launcher. `None` when there is none.
pub fn python_pid(ps: &str, leader: u32) -> Option<u32> {
    let rows: Vec<(u32, u32, &str)> = ps
        .lines()
        .filter_map(|l| {
            let l = l.trim_start();
            let (pid, rest) = l.split_once(char::is_whitespace)?;
            let rest = rest.trim_start();
            let (ppid, cmd) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            Some((pid.parse().ok()?, ppid.parse().ok()?, cmd.trim()))
        })
        .collect();
    let mut level: Vec<u32> = vec![leader];
    let mut seen: Vec<u32> = vec![leader];
    // Bounded: a pid table has no cycles, but a malformed one might.
    for _ in 0..64 {
        if level.is_empty() {
            break;
        }
        for pid in &level {
            if let Some((_, _, cmd)) = rows.iter().find(|(p, _, _)| p == pid)
                && is_python(cmd)
            {
                return Some(*pid);
            }
        }
        let mut next = Vec::new();
        for pid in &level {
            for (p, pp, _) in &rows {
                if pp == pid && !seen.contains(p) {
                    seen.push(*p);
                    next.push(*p);
                }
            }
        }
        next.sort_unstable();
        level = next;
    }
    None
}

/// Whether a `ps` command line is a Python interpreter (not debugpy's
/// adapter or launcher).
fn is_python(cmd: &str) -> bool {
    if cmd.contains("debugpy/adapter")
        || cmd.contains("debugpy/launcher")
        || cmd.split_whitespace().any(|t| t == "--for-server")
    {
        return false;
    }
    let base = |t: &str| t.rsplit('/').next().unwrap_or(t).to_string();
    let named_python = |t: &str| {
        let b = base(t);
        b.starts_with("python") || b.starts_with("Python")
    };
    let mut toks = cmd.split_whitespace();
    let Some(first) = toks.next() else {
        return false;
    };
    if named_python(first) {
        return true;
    }
    // A wrapper script named python, run by its shell.
    matches!(base(first).as_str(), "sh" | "bash" | "dash" | "zsh")
        && toks
            .next()
            .is_some_and(|t| t.contains('/') && named_python(t))
}

/// [`python_pid`] over the machine's process table now (`ps`, stdin
/// null, 5 s at most); `None` when `ps` fails.
pub async fn find_python_pid(leader: u32) -> Option<u32> {
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::process::Command::new("ps")
            .args(["-A", "-o", "pid=,ppid=,command="])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    python_pid(&String::from_utf8_lossy(&out.stdout), leader)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(p: &Path, text: &[u8]) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    const PYO3_CARGO: &str = "[package]\nname = \"nativedemo\"\nversion = \"0.1.0\"\n\n[lib]\ncrate-type = [\"cdylib\"]\n\n[dependencies]\npyo3 = { version = \"0.22\", features = [\"extension-module\"] }\n";
    const MATURIN_PY: &str = "[build-system]\nrequires = [\"maturin>=1,<2\"]\nbuild-backend = \"maturin\"\n\n[project]\nname = \"nativedemo\"\n";

    /// A uv-style venv in `dir`: `pyvenv.cfg`, `bin/python`,
    /// `lib/python3.12/site-packages/`; its site-packages.
    fn venv(dir: &Path) -> PathBuf {
        write(
            &dir.join("pyvenv.cfg"),
            b"home = /usr/bin\nversion = 3.12.0\n",
        );
        write(&dir.join("bin/python"), b"");
        let sp = dir.join("lib/python3.12/site-packages");
        std::fs::create_dir_all(&sp).unwrap();
        sp
    }

    /// A work project: `nativedemo/` (a pyo3 + maturin crate), `api/`
    /// whose venv has it installed editable (`maturin develop`), and
    /// `worker/`, a plain Python app with its own venv.
    fn project() -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().canonicalize().unwrap().join("acme");
        let krate = root.join("nativedemo");
        write(&krate.join("Cargo.toml"), PYO3_CARGO.as_bytes());
        write(&krate.join("pyproject.toml"), MATURIN_PY.as_bytes());
        write(&krate.join("src/lib.rs"), b"// pyo3 module\n");
        for app in ["api", "worker"] {
            write(
                &root.join(app).join("pyproject.toml"),
                format!("[project]\nname = \"{app}\"\n").as_bytes(),
            );
            let sp = venv(&root.join(app).join(".venv"));
            // Something every venv has: a plain package with a RECORD
            // and a `.pth` that imports.
            write(
                &sp.join("idna-3.7.dist-info/RECORD"),
                b"idna/__init__.py,sha256=x,1\n",
            );
            write(&sp.join("_virtualenv.pth"), b"import _virtualenv\n");
        }
        let sp = root.join("api/.venv/lib/python3.12/site-packages");
        let di = sp.join("nativedemo-0.1.0.dist-info");
        write(
            &di.join("direct_url.json"),
            format!(
                "{{\"url\": \"file://{}\", \"dir_info\": {{\"editable\": true}}}}",
                krate.display()
            )
            .as_bytes(),
        );
        write(
            &di.join("RECORD"),
            b"nativedemo/__init__.py,sha256=a,10\nnativedemo/nativedemo.cpython-312-darwin.so,sha256=b,20\nnativedemo-0.1.0.dist-info/RECORD,,\n",
        );
        write(&sp.join("nativedemo/__init__.py"), b"");
        write(
            &sp.join("nativedemo/nativedemo.cpython-312-darwin.so"),
            b"not really",
        );
        (t, root)
    }

    #[test]
    fn an_editable_maturin_install_in_the_app_s_venv_is_found_and_a_plain_app_is_not() {
        let (_t, root) = project();
        let api = detect(Some(&root.join("api/.venv")), &root.join("api"), &root).unwrap();
        assert_eq!(api.crates, vec![root.join("nativedemo")]);
        assert_eq!(
            api.modules,
            vec![root.join(
                "api/.venv/lib/python3.12/site-packages/nativedemo/nativedemo.cpython-312-darwin.so"
            )]
        );
        assert_eq!(api.by, NativeBy::Venv);
        // A few bytes that are no object file.
        assert_eq!(api.symbols, Symbols::Unknown);
        assert_eq!(
            api.json(),
            json!({"crates": [root.join("nativedemo")], "modules": api.modules,
                   "symbols": "unknown", "by": "venv"})
        );
        assert_eq!(
            detect(
                Some(&root.join("worker/.venv")),
                &root.join("worker"),
                &root
            ),
            None
        );
        // No venv at all: nothing either.
        assert_eq!(detect(None, &root.join("worker"), &root), None);
    }

    #[test]
    fn a_pth_install_pointing_into_the_crate_is_found() {
        let (_t, root) = project();
        // maturin's editable layout: python-source = "python", the
        // `.pth` names it, the module built into it.
        let krate = root.join("nativedemo");
        write(
            &krate.join("python/nativedemo/_native.cpython-312-x86_64-linux-gnu.so"),
            b"x",
        );
        let sp = root.join("worker/.venv/lib/python3.12/site-packages");
        write(
            &sp.join("nativedemo.pth"),
            format!("{}\n", krate.join("python").display()).as_bytes(),
        );
        let n = detect(
            Some(&root.join("worker/.venv")),
            &root.join("worker"),
            &root,
        )
        .unwrap();
        assert_eq!(n.crates, vec![krate.clone()]);
        assert_eq!(
            n.modules,
            vec![krate.join("python/nativedemo/_native.cpython-312-x86_64-linux-gnu.so")]
        );
        assert_eq!(n.by, NativeBy::Venv);
        // A `.pth` naming a plain source folder is nothing.
        std::fs::remove_file(sp.join("nativedemo.pth")).unwrap();
        write(
            &sp.join("_worker.pth"),
            format!("{}\n", root.join("worker").display()).as_bytes(),
        );
        assert_eq!(
            detect(
                Some(&root.join("worker/.venv")),
                &root.join("worker"),
                &root
            ),
            None
        );
    }

    #[test]
    fn the_app_or_the_root_being_the_crate_is_found() {
        let (_t, root) = project();
        let krate = root.join("nativedemo");
        write(&krate.join("python/nativedemo/nativedemo.abi3.so"), b"x");
        let n = detect(None, &krate, &root).unwrap();
        assert_eq!(n.crates, vec![krate.clone()]);
        assert_eq!(
            n.modules,
            vec![krate.join("python/nativedemo/nativedemo.abi3.so")]
        );
        assert_eq!(n.by, NativeBy::App);
        // The root is the crate (a single-app repo, the app at `.`).
        let n = detect(None, &krate.join("python"), &krate).unwrap();
        assert_eq!(n.crates, vec![krate]);
        assert_eq!(n.by, NativeBy::App);
    }

    #[test]
    fn the_setting_turns_it_off_or_on() {
        let (_t, root) = project();
        let v = root.join("api/.venv");
        assert_eq!(
            with_setting(NativeDebug::Off, Some(&v), &root.join("api"), &root),
            None
        );
        assert_eq!(
            with_setting(NativeDebug::Auto, Some(&v), &root.join("api"), &root).map(|n| n.by),
            Some(NativeBy::Venv)
        );
        assert_eq!(
            with_setting(NativeDebug::On, Some(&v), &root.join("api"), &root).map(|n| n.by),
            Some(NativeBy::Venv),
            "on with one found: what was found"
        );
        let w = root.join("worker/.venv");
        let on = with_setting(NativeDebug::On, Some(&w), &root.join("worker"), &root).unwrap();
        assert_eq!(
            on,
            Native {
                crates: vec![],
                modules: vec![],
                symbols: Symbols::Unknown,
                by: NativeBy::Setting
            }
        );
    }

    #[test]
    fn of_app_resolves_the_venv_as_a_launch_does() {
        let (_t, root) = project();
        let mut api = App::new("api", "api", crate::model::AppKind::Python);
        let n = of_app(&api, &root).unwrap();
        assert_eq!(n.crates, vec![root.join("nativedemo")]);
        api.native_debug = NativeDebug::Off;
        assert_eq!(of_app(&api, &root), None);
        let worker = App::new("worker", "worker", crate::model::AppKind::Python);
        assert_eq!(of_app(&worker, &root), None);
    }

    #[test]
    fn what_is_a_pyo3_crate() {
        assert!(cargo_uses_pyo3("[dependencies]\npyo3 = \"0.22\"\n"));
        assert!(cargo_uses_pyo3("[dependencies]\npyo3.workspace = true\n"));
        assert!(cargo_uses_pyo3("[dependencies.pyo3]\nversion = \"0.22\"\n"));
        assert!(cargo_uses_pyo3(
            "[target.'cfg(unix)'.dependencies]\npyo3 = { version = \"0.22\" }\n"
        ));
        // Named elsewhere: not a crate that uses it.
        assert!(!cargo_uses_pyo3(
            "[workspace.dependencies]\npyo3 = \"0.22\"\n"
        ));
        assert!(!cargo_uses_pyo3("[dependencies]\npyo3-log = \"0.1\"\n"));
        assert!(!cargo_uses_pyo3(
            "# pyo3 = \"0.22\"\n[dependencies]\nserde = \"1\"\n"
        ));
        let t = tempfile::tempdir().unwrap();
        // maturin with the crate in `rust/`, and by manifest-path.
        let a = t.path().join("a");
        write(&a.join("pyproject.toml"), MATURIN_PY.as_bytes());
        write(&a.join("rust/Cargo.toml"), b"[package]\nname = \"a\"\n");
        assert_eq!(crate_of(&a), Some(a.join("rust")));
        let b = t.path().join("b");
        write(
            &b.join("pyproject.toml"),
            format!("{MATURIN_PY}\n[tool.maturin]\nmanifest-path = \"crates/core/Cargo.toml\"\n")
                .as_bytes(),
        );
        write(
            &b.join("crates/core/Cargo.toml"),
            b"[package]\nname = \"b\"\n",
        );
        assert_eq!(crate_of(&b), Some(b.join("crates/core")));
        // Another backend: no.
        let c = t.path().join("c");
        write(
            &c.join("pyproject.toml"),
            b"[build-system]\nbuild-backend = \"hatchling.build\"\n# maturin someday\n",
        );
        write(&c.join("Cargo.toml"), b"[package]\nname = \"c\"\n");
        assert_eq!(crate_of(&c), None);
    }

    #[test]
    fn file_urls_and_records() {
        assert_eq!(
            file_url_path("file:///Users/me/work/my%20crate"),
            Some(PathBuf::from("/Users/me/work/my crate"))
        );
        assert_eq!(
            file_url_path("file://localhost/x"),
            Some(PathBuf::from("/x"))
        );
        assert_eq!(file_url_path("https://example.test/x"), None);
        assert_eq!(
            record_files("a/b.so,sha256=x,1\n\"c,d.so\",,\n\n"),
            vec!["a/b.so".to_string(), "c,d.so".to_string()]
        );
    }

    /// A small ELF: a null section, `.shstrtab`, and `extra` (64-bit or
    /// 32-bit, either byte order).
    fn elf(extra: &str, is64: bool, le: bool) -> Vec<u8> {
        let names = format!("\0.shstrtab\0{extra}\0");
        let (hdr, ent) = if is64 { (64usize, 64usize) } else { (52, 40) };
        let names_off = hdr;
        let shoff = names_off + names.len();
        let mut b = vec![0u8; shoff + 3 * ent];
        b[..4].copy_from_slice(b"\x7fELF");
        b[4] = if is64 { 2 } else { 1 };
        b[5] = if le { 1 } else { 2 };
        b[6] = 1;
        let put = |b: &mut Vec<u8>, at: usize, v: u64, n: usize| {
            let bytes = v.to_le_bytes();
            for i in 0..n {
                b[at + i] = if le { bytes[i] } else { bytes[n - 1 - i] };
            }
        };
        b[names_off..names_off + names.len()].copy_from_slice(names.as_bytes());
        if is64 {
            put(&mut b, 0x28, shoff as u64, 8);
            put(&mut b, 0x3a, ent as u64, 2);
            put(&mut b, 0x3c, 3, 2);
            put(&mut b, 0x3e, 1, 2);
        } else {
            put(&mut b, 0x20, shoff as u64, 4);
            put(&mut b, 0x2e, ent as u64, 2);
            put(&mut b, 0x30, 3, 2);
            put(&mut b, 0x32, 1, 2);
        }
        // Section 1: .shstrtab (name 1); section 2: `extra` (name 11).
        for (i, name) in [(1usize, 1u64), (2, 11)] {
            let at = shoff + i * ent;
            put(&mut b, at, name, 4);
            if is64 {
                put(&mut b, at + 0x18, names_off as u64, 8);
                put(&mut b, at + 0x20, names.len() as u64, 8);
            } else {
                put(&mut b, at + 0x10, names_off as u64, 4);
                put(&mut b, at + 0x14, names.len() as u64, 4);
            }
        }
        b
    }

    #[test]
    fn elf_debug_info_by_section_headers() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("m.so");
        for (is64, le) in [(true, true), (false, true), (true, false), (false, false)] {
            std::fs::write(&p, elf(".debug_info", is64, le)).unwrap();
            assert_eq!(symbols_of(&p), Symbols::Yes, "64 {is64} le {le}");
            std::fs::write(&p, elf(".zdebug_info", is64, le)).unwrap();
            assert_eq!(symbols_of(&p), Symbols::Yes);
            std::fs::write(&p, elf(".text", is64, le)).unwrap();
            assert_eq!(symbols_of(&p), Symbols::No, "64 {is64} le {le}");
        }
        // Cut short: unknown.
        let mut cut = elf(".debug_info", true, true);
        cut.truncate(70);
        std::fs::write(&p, cut).unwrap();
        assert_eq!(symbols_of(&p), Symbols::Unknown);
    }

    /// A 64-bit little-endian Mach-O with one LC_SYMTAB whose string
    /// table holds `strings`, and a `segment` LC_SEGMENT_64.
    fn macho(strings: &[u8], segment: &str) -> Vec<u8> {
        let symtab = 24usize;
        let seg = 72usize;
        let cmds = symtab + seg;
        let str_off = 32 + cmds;
        let mut b = vec![0u8; str_off];
        b[..4].copy_from_slice(&0xfeed_facfu32.to_le_bytes());
        b[16..20].copy_from_slice(&2u32.to_le_bytes());
        b[20..24].copy_from_slice(&(cmds as u32).to_le_bytes());
        let at = 32;
        b[at..at + 4].copy_from_slice(&2u32.to_le_bytes());
        b[at + 4..at + 8].copy_from_slice(&(symtab as u32).to_le_bytes());
        b[at + 16..at + 20].copy_from_slice(&(str_off as u32).to_le_bytes());
        b[at + 20..at + 24].copy_from_slice(&(strings.len() as u32).to_le_bytes());
        let at = 32 + symtab;
        b[at..at + 4].copy_from_slice(&0x19u32.to_le_bytes());
        b[at + 4..at + 8].copy_from_slice(&(seg as u32).to_le_bytes());
        b[at + 8..at + 8 + segment.len()].copy_from_slice(segment.as_bytes());
        b.extend_from_slice(strings);
        b
    }

    #[test]
    fn macho_debug_map_dsym_and_dwarf() {
        let t = tempfile::tempdir().unwrap();
        let m = t.path().join("nativedemo.cpython-312-darwin.so");
        let obj = t
            .path()
            .join("target/debug/deps/nativedemo-1a2b.nativedemo.3c4d-cgu.0.rcgu.o");
        let strings = format!("\0_PyInit_nativedemo\0{}\0/x/lib.rs\0", obj.display());
        std::fs::write(&m, macho(strings.as_bytes(), "__TEXT")).unwrap();
        assert_eq!(symbols_of(&m), Symbols::No, "the object files are gone");
        write(&obj, b"obj");
        assert_eq!(
            symbols_of(&m),
            Symbols::Yes,
            "the debug map's objects are there"
        );
        // No debug map at all.
        std::fs::write(&m, macho(b"\0_PyInit_nativedemo\0", "__TEXT")).unwrap();
        assert_eq!(symbols_of(&m), Symbols::No);
        // A __DWARF segment.
        std::fs::write(&m, macho(b"\0", "__DWARF")).unwrap();
        assert_eq!(symbols_of(&m), Symbols::Yes);
        // A dSYM beside it.
        std::fs::write(&m, macho(b"\0", "__TEXT")).unwrap();
        std::fs::create_dir_all(t.path().join("nativedemo.cpython-312-darwin.so.dSYM")).unwrap();
        assert_eq!(symbols_of(&m), Symbols::Yes);
        // A fat file whose first architecture is that thin one.
        let fat_m = t.path().join("fat.so");
        let thin = macho(b"\0", "__DWARF");
        let mut fat = Vec::new();
        fat.extend_from_slice(&0xcafe_babeu32.to_be_bytes());
        fat.extend_from_slice(&1u32.to_be_bytes());
        let mut arch = [0u8; 20];
        arch[8..12].copy_from_slice(&4096u32.to_be_bytes());
        arch[12..16].copy_from_slice(&(thin.len() as u32).to_be_bytes());
        fat.extend_from_slice(&arch);
        fat.resize(4096, 0);
        fat.extend_from_slice(&thin);
        std::fs::write(&fat_m, fat).unwrap();
        assert_eq!(symbols_of(&fat_m), Symbols::Yes);
        // A `.pyd`: its `.pdb` beside it, else unknown.
        let pyd = t.path().join("nativedemo.cp312-win_amd64.pyd");
        std::fs::write(&pyd, b"MZ").unwrap();
        assert_eq!(symbols_of(&pyd), Symbols::Unknown);
        std::fs::write(t.path().join("nativedemo.pdb"), b"").unwrap();
        assert_eq!(symbols_of(&pyd), Symbols::Yes);
    }

    #[test]
    fn app_set_lines() {
        let n = Native {
            crates: vec![PathBuf::from("/w/acme/nativedemo")],
            modules: vec![],
            symbols: Symbols::No,
            by: NativeBy::Venv,
        };
        assert_eq!(
            lines("acme/api", NativeDebug::Auto, Some(&n)),
            vec![
                "acme/api: native debug auto: pyo3 crate at /w/acme/nativedemo, symbols: no",
                "acme/api: the extension was built without debug symbols: run maturin develop (not --release), or set [profile.release] debug = true",
            ]
        );
        assert_eq!(
            lines("acme/api", NativeDebug::Auto, None),
            vec!["acme/api: native debug auto: no Rust extension found"]
        );
        assert_eq!(
            lines("acme/api", NativeDebug::Off, None),
            vec!["acme/api: native debug off"]
        );
        let on = Native {
            crates: vec![],
            modules: vec![],
            symbols: Symbols::Unknown,
            by: NativeBy::Setting,
        };
        assert_eq!(
            lines("acme/api", NativeDebug::On, Some(&on)),
            vec![
                "acme/api: native debug on: no Rust extension found (a native debugger still attaches)"
            ]
        );
    }

    #[test]
    fn the_python_interpreter_of_a_process_group() {
        // `uv run python -m debugpy …`: uv leads, python is its child,
        // debugpy's adapter (double-forked, but here in the tree) and a
        // python the program spawned are skipped or deeper.
        let ps = "    1     0 /sbin/launchd
  100     1 /Users/me/.local/bin/uv run --no-sync python -Xfrozen_modules=off -m debugpy --listen 127.0.0.1:5678 serve.py
  101   100 /Users/me/w/acme/api/.venv/bin/python3.12 -Xfrozen_modules=off -m debugpy --listen 127.0.0.1:5678 serve.py
  102   101 /Users/me/w/acme/api/.venv/bin/python /Users/me/w/acme/api/.venv/lib/python3.12/site-packages/debugpy/adapter --for-server 5679 --host 127.0.0.1 --port 5678
  103   101 /Users/me/w/acme/api/.venv/bin/python -c 'child work'
  200     1 /usr/bin/python3 other.py
";
        assert_eq!(python_pid(ps, 100), Some(101));
        // A direct `.venv/bin/python -m debugpy …`: the leader itself.
        assert_eq!(python_pid(ps, 101), Some(101));
        // The adapter alone in the tree: skipped.
        let adapter_only = "  300     1 /bin/sh -c x\n  301   300 /v/bin/python /v/debugpy/adapter --for-server 1 --port 5678\n";
        assert_eq!(python_pid(adapter_only, 300), None);
        // macOS framework Python, and a wrapper script named python run
        // by its shell (the scenarios' stand-in).
        let fw = "  400     1 /Library/Frameworks/Python.framework/Versions/3.12/Resources/Python.app/Contents/MacOS/Python -m debugpy x\n";
        assert_eq!(python_pid(fw, 400), Some(400));
        let sh = "  500     1 /bin/sh /s/home/bin/uv run python serve.py\n  501   500 /bin/sh /s/acme/api/.venv/bin/python -m debugpy --listen 127.0.0.1:5678 serve.py\n  502   501 /s/issei fake listen 1 --debug-port 5678\n";
        assert_eq!(python_pid(sh, 500), Some(501));
        // `sh -c …` is not a python script.
        assert_eq!(python_pid("  600 1 /bin/sh -c python\n", 600), None);
        // Nothing there, or the leader gone.
        assert_eq!(python_pid("  700 1 /usr/bin/node app.js\n", 700), None);
        assert_eq!(python_pid("", 42), None);
    }
}
