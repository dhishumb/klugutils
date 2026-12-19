//! Where each klugutils product keeps its files, and which Keychain account
//! its store key is filed under (docs/plans/klug-migrate.md, wave 1).
//!
//! - **The root** is `$KLUG_HOME`, else `$HOME/.klugutils` ([`root`]).
//! - **A product's folder** is `<root>/data/<name>`, whether or not it
//!   exists yet ([`data_dir`]): a running product never looks at the folder
//!   it used before the move to decide where its files are. The old folders
//!   ([`legacy_dir`] and the Tatami and recovery twins) are still named here
//!   so klug and the installers can tell a machine whose files were never
//!   moved (moving them ended with the klugutils tag `last-migrate`), and
//!   for [`unmigrated`], the one line a product prints at start then.
//! - **Sockets** stay inside the product's folder (`data/<t>/run/…`), after
//!   `$XDG_RUNTIME_DIR` as each product honours it today ([`run_dir`],
//!   [`socket_path`]).
//! - **The Keychain account** is the plain one (`db-key`) only for the user's
//!   real folder, old or new, under the home the password database gives this
//!   uid; any other folder gets `db-key-<12 hex of sha256(canonical dir)>`
//!   ([`is_real_dir`], [`key_account`]).
//!
//! What stays in each product, in front of these functions: its own override
//! variables (`PLY_STATE_DIR`, `KLUDGE_DB_PATH`, `ISSEI_HOME`, `PLUCK_HOME`,
//! `ERMINE_DIR`, `TATAMI_CONFIG`, `TATAMI_STATE_DIR`, `TATAMI_SOCK`,
//! `DHISHUMB_RECOVERY_PUB`), its test-process guards, and its fallback when
//! there is no home at all (a `None` here). The platform's `XDG_*` variables
//! are honoured here, exactly as each product reads them today.
//!
//! Every function has an `_in` twin that takes an [`Env`], so tests (here and
//! in the products) inject the environment and the password database's home
//! instead of reading the real ones. [`MapEnv`] is a ready-made fake.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Overrides the root (`~/.klugutils`). klug reads it too.
pub const ROOT_ENV: &str = "KLUG_HOME";
/// The root's name under `$HOME`.
pub const ROOT_DIR: &str = ".klugutils";
/// The folder under the root that holds one folder per product.
pub const DATA_DIR: &str = "data";
/// The shared age recovery recipient's file name, in the root.
pub const RECOVERY_PUB_FILE: &str = "recovery.pub";
/// Longest socket path macOS accepts, counting the NUL `bind` appends
/// (`sockaddr_un.sun_path`). Linux allows 108.
pub const SUN_PATH_MAX_MACOS: usize = 104;

/// One of the products.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Product {
    Ply,
    Kludge,
    Issei,
    Pluck,
    Ermine,
    Yoink,
    Tatami,
    /// The eighth (2026-12-19): macOS only, installed only when named.
    Earwig,
}

impl Product {
    /// Every product.
    pub const ALL: [Product; 8] = [
        Product::Ply,
        Product::Kludge,
        Product::Issei,
        Product::Pluck,
        Product::Ermine,
        Product::Yoink,
        Product::Tatami,
        Product::Earwig,
    ];

    /// The folder name under `data/` (and the product's command).
    pub fn name(self) -> &'static str {
        match self {
            Product::Ply => "ply",
            Product::Kludge => "kludge",
            Product::Issei => "issei",
            Product::Pluck => "pluck",
            Product::Ermine => "ermine",
            Product::Yoink => "yoink",
            Product::Tatami => "tatami",
            Product::Earwig => "earwig",
        }
    }

    /// The old folder relative to the user's real home, as the Keychain rule
    /// knows it: no `XDG_*` variable moves it (see [`is_real_dir`]). Tatami
    /// has three old folders and no Keychain item, so none; Earwig keeps no
    /// Keychain item either (its old folder is [`earwig_legacy_dir`]).
    pub fn legacy_home_relative(self) -> Option<&'static str> {
        match self {
            Product::Ply => Some(".ply"),
            Product::Kludge => Some(".kludge"),
            Product::Issei => Some(".config/issei"),
            Product::Pluck => Some(".pluck"),
            Product::Ermine => Some(".ermine"),
            Product::Yoink => Some(".yoink"),
            Product::Tatami | Product::Earwig => None,
        }
    }

    /// The socket's file name: in [`run_dir`] for Ply, Kludge and Tatami, in
    /// the data folder itself for Pluck (`brand::SOCKET_FILE`). Issei and
    /// Yoink have none; Ermine's lives in the runtime dir under a hash of its
    /// folder (products/ermine/crates/ermine-rpc/src/lib.rs), not here.
    /// Earwig has no daemon and no socket of its own.
    pub fn socket_file(self) -> Option<&'static str> {
        match self {
            Product::Ply | Product::Tatami => Some("sock"),
            Product::Kludge => Some("server.sock"),
            Product::Pluck => Some("pluck.sock"),
            Product::Issei | Product::Ermine | Product::Yoink | Product::Earwig => None,
        }
    }
}

// ---------------------------------------------------------------------------
// The environment

/// What the path functions read from outside: environment variables and the
/// home directory the password database gives this uid.
pub trait Env {
    /// Like `std::env::var_os`.
    fn var_os(&self, key: &str) -> Option<OsString>;
    /// This uid's home from the password database (`getpwuid_r`), never
    /// `$HOME`: a scratch `HOME=/tmp/x` is not the user's real home.
    fn passwd_home(&self) -> Option<PathBuf>;
}

/// The real process environment and password database.
#[derive(Debug, Clone, Copy, Default)]
pub struct System;

impl Env for System {
    fn var_os(&self, key: &str) -> Option<OsString> {
        std::env::var_os(key)
    }

    fn passwd_home(&self) -> Option<PathBuf> {
        passwd_home()
    }
}

/// A fake [`Env`] for tests: only the variables given, and the password
/// database home given (none by default).
#[derive(Debug, Clone, Default)]
pub struct MapEnv {
    vars: Vec<(String, OsString)>,
    passwd_home: Option<PathBuf>,
}

impl MapEnv {
    pub fn new() -> MapEnv {
        MapEnv::default()
    }

    /// Sets `key` (a later value for the same key wins).
    pub fn with_var(mut self, key: &str, value: impl Into<OsString>) -> MapEnv {
        self.vars.retain(|(k, _)| k != key);
        self.vars.push((key.to_string(), value.into()));
        self
    }

    /// Sets the password database's home for this uid.
    pub fn with_passwd_home(mut self, home: impl Into<PathBuf>) -> MapEnv {
        self.passwd_home = Some(home.into());
        self
    }
}

impl Env for MapEnv {
    fn var_os(&self, key: &str) -> Option<OsString> {
        self.vars
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    }

    fn passwd_home(&self) -> Option<PathBuf> {
        self.passwd_home.clone()
    }
}

/// This uid's home directory from the password database (`getuid`, as Ply,
/// Issei and Ermine do; Kludge uses `geteuid`, the same for a non-setuid
/// process).
#[cfg(unix)]
pub fn passwd_home() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut size = 16 * 1024;
    loop {
        let mut buf = vec![0 as libc::c_char; size];
        // SAFETY: `passwd` is plain integers and pointers; all-zero is a valid
        // value that getpwuid_r overwrites.
        let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
        let mut out: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: every pointer is valid for the call, and `buf` (which the
        // strings in `pw` point into) outlives the reads of `pw` below.
        let rc = unsafe {
            libc::getpwuid_r(
                libc::getuid(),
                &mut pw,
                buf.as_mut_ptr(),
                buf.len(),
                &mut out,
            )
        };
        if rc == libc::ERANGE && size < 1024 * 1024 {
            size *= 4;
            continue;
        }
        if rc != 0 || out.is_null() || pw.pw_dir.is_null() {
            return None;
        }
        // SAFETY: `pw_dir` is a NUL-terminated string inside `buf`.
        let dir = unsafe { std::ffi::CStr::from_ptr(pw.pw_dir) };
        if dir.to_bytes().is_empty() {
            return None;
        }
        return Some(PathBuf::from(std::ffi::OsStr::from_bytes(dir.to_bytes())));
    }
}

/// No password database off Unix: never the real home.
#[cfg(not(unix))]
pub fn passwd_home() -> Option<PathBuf> {
    None
}

/// `std::env::var` semantics: set and valid UTF-8 (an empty value counts).
fn var_utf8(env: &dyn Env, key: &str) -> Option<String> {
    env.var_os(key)?.into_string().ok()
}

/// Set and not empty.
fn var_nonempty(env: &dyn Env, key: &str) -> Option<OsString> {
    env.var_os(key).filter(|v| !v.is_empty())
}

/// `$HOME` as `std::env::var_os("HOME")` gives it (an empty value counts):
/// how Ply, Ermine, Yoink and Tatami's state and socket code read it.
fn home_raw(env: &dyn Env) -> Option<PathBuf> {
    env.var_os("HOME").map(PathBuf::from)
}

/// `$HOME` when set and not empty, else the password database's: what the
/// `dirs` and `directories` crates give (Kludge, Issei, Pluck, Tatami's
/// config).
fn home_dirs(env: &dyn Env) -> Option<PathBuf> {
    var_nonempty(env, "HOME")
        .map(PathBuf::from)
        .or_else(|| env.passwd_home())
}

// ---------------------------------------------------------------------------
// The root and each product's folder

/// `$KLUG_HOME` when set and not empty, else `$HOME/.klugutils`. `None` with
/// neither.
pub fn root() -> Option<PathBuf> {
    root_in(&System)
}

/// [`root`] with the environment given.
pub fn root_in(env: &dyn Env) -> Option<PathBuf> {
    if let Some(r) = var_nonempty(env, ROOT_ENV) {
        return Some(PathBuf::from(r));
    }
    Some(PathBuf::from(var_nonempty(env, "HOME")?).join(ROOT_DIR))
}

/// `<root>/data/<name>`, whether or not it exists.
pub fn new_dir(p: Product) -> Option<PathBuf> {
    new_dir_in(&System, p)
}

/// [`new_dir`] with the environment given.
pub fn new_dir_in(env: &dyn Env, p: Product) -> Option<PathBuf> {
    Some(root_in(env)?.join(DATA_DIR).join(p.name()))
}

/// The folder each product used before the move, exactly as it found it
/// (its own override variable left out: that stays in the product). Only
/// klug (`check`, and `setup`/`update`/`install`, which leave a product
/// whose files are still there alone) and [`unmigrated`] look here; no
/// product resolves its folder to it any more:
///
/// - **Ply:** `$XDG_DATA_HOME/ply` (any value `std::env::var` accepts, empty
///   included), else `$HOME/.ply` (`var_os`, empty included).
///   products/ply/crates/ply-daemon/src/storage.rs `default_dir` (after
///   `PLY_STATE_DIR`). With no `$HOME` Ply uses `/tmp/ply-$USER-state`.
/// - **Kludge:** `<home>/.kludge`, `<home>` as `dirs::home_dir` gives it
///   (`$HOME` when not empty, else the password database).
///   products/kludge/crates/kludge-core/src/paths.rs, and
///   products/kludge/crates/kludge-storage/src/sqlite_store.rs
///   `default_db_path` (after `KLUDGE_DB_PATH`). No `XDG_*` variable.
/// - **Issei:** `$XDG_CONFIG_HOME/issei` (`var_os`, empty included), else
///   `<home>/.config/issei` (`directories`' home, as Kludge's).
///   products/issei/src/db/mod.rs `store_root` (after `ISSEI_HOME`).
/// - **Pluck:** `<home>/.pluck` (`directories`' home).
///   products/pluck/src/paths.rs `dir` / `default_dir` (after `PLUCK_HOME`).
/// - **Ermine:** `$HOME/.ermine` (`var_os`, empty included).
///   products/ermine/crates/ermine-app/src/main.rs and
///   products/ermine/crates/ermine-rpc/src/lib.rs `ermine_dir` (after
///   `ERMINE_DIR`).
/// - **Yoink:** `$HOME/.yoink` (`var_os`, empty included).
///   products/yoink/crates/yoink-desktop/src/storage.rs `default_data_dir`.
/// - **Tatami:** `None`; it has three old folders, see
///   [`tatami_legacy_config_dir`], [`tatami_legacy_state_dir`] and
///   [`tatami_legacy_run_dir`].
/// - **Earwig:** `None`. It joined after moving folders ended, so klug
///   never holds it back for an old folder: Earwig moves its own
///   [`earwig_legacy_dir`] into its new one on first start.
///
/// `None` when there is no home to put it under.
pub fn legacy_dir(p: Product) -> Option<PathBuf> {
    legacy_dir_in(&System, p)
}

/// [`legacy_dir`] with the environment given.
pub fn legacy_dir_in(env: &dyn Env, p: Product) -> Option<PathBuf> {
    match p {
        Product::Ply => match var_utf8(env, "XDG_DATA_HOME") {
            Some(d) => Some(PathBuf::from(d).join("ply")),
            None => Some(home_raw(env)?.join(".ply")),
        },
        Product::Kludge => Some(home_dirs(env)?.join(".kludge")),
        Product::Issei => match env.var_os("XDG_CONFIG_HOME") {
            Some(d) => Some(PathBuf::from(d).join("issei")),
            None => Some(home_dirs(env)?.join(".config").join("issei")),
        },
        Product::Pluck => Some(home_dirs(env)?.join(".pluck")),
        Product::Ermine => Some(home_raw(env)?.join(".ermine")),
        Product::Yoink => Some(home_raw(env)?.join(".yoink")),
        Product::Tatami | Product::Earwig => None,
    }
}

/// Earwig's folder before it joined klugutils (0.1.0), exactly as it found
/// it: `$HOME/Library/Application Support/earwig` on macOS (`var_os`, empty
/// included); elsewhere `$XDG_DATA_HOME/earwig` (`var_os`), else
/// `$HOME/.local/share/earwig` (0.1.0's proxy/mod.rs `real_data_dir`).
/// products/earwig/crates/earwig-core/src/datadir.rs: Earwig moves
/// what is there into [`data_dir`] once, on its first start (the CA kept);
/// klug does not look here ([`legacy_dir`] is `None` for Earwig). `None`
/// with no `$HOME`.
pub fn earwig_legacy_dir() -> Option<PathBuf> {
    earwig_legacy_dir_in(&System)
}

/// [`earwig_legacy_dir`] with the environment given.
pub fn earwig_legacy_dir_in(env: &dyn Env) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        return Some(
            home_raw(env)?
                .join("Library")
                .join("Application Support")
                .join("earwig"),
        );
    }
    match env.var_os("XDG_DATA_HOME") {
        Some(d) => Some(PathBuf::from(d).join("earwig")),
        None => Some(home_raw(env)?.join(".local").join("share").join("earwig")),
    }
}

/// The product's folder, `<root>/data/<name>`, whether or not it exists:
/// the product creates it as it needs it. Never the old folder: a machine
/// whose files were never moved starts empty here, and [`unmigrated`] says
/// so. For Tatami use [`tatami_config_dir`], [`tatami_state_dir`] and
/// [`run_dir`], its three folders under this one.
///
/// [`new_dir`], except for Kludge, Issei and Pluck with neither `$KLUG_HOME`
/// nor a non-empty `$HOME`: those found their old folder under the password
/// database's home then (the `dirs` crates' home), so their folder is
/// `<passwd home>/.klugutils/data/<name>`. `None` with no home at all.
pub fn data_dir(p: Product) -> Option<PathBuf> {
    data_dir_in(&System, p)
}

/// [`data_dir`] with the environment given.
pub fn data_dir_in(env: &dyn Env, p: Product) -> Option<PathBuf> {
    new_dir_in(env, p).or_else(|| match p {
        Product::Kludge | Product::Issei | Product::Pluck => Some(
            env.passwd_home()?
                .join(ROOT_DIR)
                .join(DATA_DIR)
                .join(p.name()),
        ),
        _ => None,
    })
}

/// The old folder still holding the product's files, when the move never
/// happened on this machine: [`data_dir`] is not a folder and the old one
/// ([`legacy_dir`]; for Tatami its old state or config folder) is. `None`
/// otherwise, including once the new folder exists, whatever is left in the
/// old one.
///
/// A product asks this at start, when its own override variable is not set,
/// and prints one plain line naming the old folder (moving it ended with the
/// klugutils tag `last-migrate`: check out that tag, run `./klug update`
/// there), then carries on with the new folder. It never moves anything.
pub fn unmigrated(p: Product) -> Option<PathBuf> {
    unmigrated_in(&System, p)
}

/// [`unmigrated`] with the environment given.
pub fn unmigrated_in(env: &dyn Env, p: Product) -> Option<PathBuf> {
    if data_dir_in(env, p)?.is_dir() {
        return None;
    }
    let old = match p {
        Product::Tatami => vec![
            tatami_legacy_state_dir_in(env),
            tatami_legacy_config_dir_in(env),
        ],
        _ => vec![legacy_dir_in(env, p)],
    };
    old.into_iter().flatten().find(|d| d.is_dir())
}

// ---------------------------------------------------------------------------
// Sockets

/// The folder that held the socket of Ply, Kludge or Tatami before the move,
/// without `$XDG_RUNTIME_DIR`; [`run_dir`] no longer looks here:
///
/// - **Ply:** `$HOME/.ply/run` (`var_os`; not moved by `XDG_DATA_HOME`).
///   products/ply/crates/ply-daemon/src/sock.rs `socket_path`. With no
///   `$HOME` Ply uses `/tmp/ply-$USER`.
/// - **Kludge:** `<home>/.kludge/run` (`dirs::home_dir`).
///   products/kludge/crates/kludge-core/src/paths.rs `runtime_dir_path`.
/// - **Tatami:** `$HOME/.tatami/run` (`var_os`).
///   products/tatami/crates/tatami-protocol/src/sock.rs `socket_dir`. With
///   no `$HOME` Tatami uses `/tmp/tatami-$USER`.
///
/// `None` for the other products.
pub fn legacy_run_dir(p: Product) -> Option<PathBuf> {
    legacy_run_dir_in(&System, p)
}

/// [`legacy_run_dir`] with the environment given.
pub fn legacy_run_dir_in(env: &dyn Env, p: Product) -> Option<PathBuf> {
    match p {
        Product::Ply => Some(home_raw(env)?.join(".ply").join("run")),
        Product::Kludge => Some(home_dirs(env)?.join(".kludge").join("run")),
        Product::Tatami => Some(home_raw(env)?.join(".tatami").join("run")),
        _ => None,
    }
}

/// The folder holding the socket of Ply, Kludge or Tatami:
///
/// 1. `$XDG_RUNTIME_DIR/<name>` as each reads it today: Ply any value
///    `std::env::var` accepts (empty included), Kludge only a non-empty one,
///    Tatami any value `var_os` gives (empty included);
/// 2. else `<data_dir>/run`, whether or not it exists yet.
///
/// `None` for the other products, and with no home.
pub fn run_dir(p: Product) -> Option<PathBuf> {
    run_dir_in(&System, p)
}

/// [`run_dir`] with the environment given.
pub fn run_dir_in(env: &dyn Env, p: Product) -> Option<PathBuf> {
    let xdg = match p {
        Product::Ply => var_utf8(env, "XDG_RUNTIME_DIR").map(PathBuf::from),
        Product::Kludge => var_nonempty(env, "XDG_RUNTIME_DIR").map(PathBuf::from),
        Product::Tatami => env.var_os("XDG_RUNTIME_DIR").map(PathBuf::from),
        _ => return None,
    };
    if let Some(x) = xdg {
        return Some(x.join(p.name()));
    }
    Some(data_dir_in(env, p)?.join("run"))
}

/// The product's Unix socket: `<run_dir>/sock` (Ply, Tatami),
/// `<run_dir>/server.sock` (Kludge), `<data_dir>/pluck.sock` (Pluck).
/// `None` for the others. Tatami's `TATAMI_SOCK` and Pluck's `PLUCK_HOME`
/// stay in front, in the product.
pub fn socket_path(p: Product) -> Option<PathBuf> {
    socket_path_in(&System, p)
}

/// [`socket_path`] with the environment given.
pub fn socket_path_in(env: &dyn Env, p: Product) -> Option<PathBuf> {
    let file = p.socket_file()?;
    match p {
        Product::Pluck => Some(data_dir_in(env, p)?.join(file)),
        _ => Some(run_dir_in(env, p)?.join(file)),
    }
}

// ---------------------------------------------------------------------------
// Tatami's three folders

/// Tatami's old config folder (config.toml, keymaps/), as
/// products/tatami/crates/tatami-config/src/lib.rs `config_path_from`
/// resolves it after `TATAMI_CONFIG`: `$XDG_CONFIG_HOME/tatami` (only a
/// non-empty value), else `<home>/.config/tatami` (`dirs::home_dir`) - unless
/// that folder has no config.toml and `<home>/.tatami/config.toml` exists,
/// when it is `<home>/.tatami`. With no home Tatami uses the temp dir as the
/// home; here that is `None` unless `$XDG_CONFIG_HOME` is set.
pub fn tatami_legacy_config_dir() -> Option<PathBuf> {
    tatami_legacy_config_dir_in(&System)
}

/// [`tatami_legacy_config_dir`] with the environment given.
pub fn tatami_legacy_config_dir_in(env: &dyn Env) -> Option<PathBuf> {
    let home = home_dirs(env);
    let base = match var_nonempty(env, "XDG_CONFIG_HOME") {
        Some(x) => PathBuf::from(x),
        None => home.as_ref()?.join(".config"),
    };
    let primary = base.join("tatami");
    if let Some(home) = home {
        let oldest = home.join(".tatami");
        if !primary.join("config.toml").exists() && oldest.join("config.toml").exists() {
            return Some(oldest);
        }
    }
    Some(primary)
}

/// Tatami's old state folder (state.json, profiles/, desks/, log/), as
/// products/tatami/crates/tatami-state/src/paths.rs `state_dir` resolves it
/// after `TATAMI_STATE_DIR`: `$XDG_STATE_HOME/tatami` (`var_os`, empty
/// included), else `$HOME/.local/state/tatami` (`var_os`). With neither
/// Tatami uses `/tmp/tatami-state`; here `None`.
pub fn tatami_legacy_state_dir() -> Option<PathBuf> {
    tatami_legacy_state_dir_in(&System)
}

/// [`tatami_legacy_state_dir`] with the environment given.
pub fn tatami_legacy_state_dir_in(env: &dyn Env) -> Option<PathBuf> {
    if let Some(x) = env.var_os("XDG_STATE_HOME") {
        return Some(PathBuf::from(x).join("tatami"));
    }
    Some(home_raw(env)?.join(".local").join("state").join("tatami"))
}

/// Tatami's old socket folder, `$HOME/.tatami/run`:
/// [`legacy_run_dir`]`(Product::Tatami)`.
pub fn tatami_legacy_run_dir() -> Option<PathBuf> {
    tatami_legacy_run_dir_in(&System)
}

/// [`tatami_legacy_run_dir`] with the environment given.
pub fn tatami_legacy_run_dir_in(env: &dyn Env) -> Option<PathBuf> {
    legacy_run_dir_in(env, Product::Tatami)
}

/// `data/tatami/config`, whether or not it exists. With neither `$KLUG_HOME`
/// nor a non-empty `$HOME`, under the password database's home, as Tatami's
/// config lookup (`dirs::home_dir`) found its old folder.
pub fn tatami_config_dir() -> Option<PathBuf> {
    tatami_config_dir_in(&System)
}

/// [`tatami_config_dir`] with the environment given.
pub fn tatami_config_dir_in(env: &dyn Env) -> Option<PathBuf> {
    let root = root_in(env).or_else(|| Some(env.passwd_home()?.join(ROOT_DIR)))?;
    Some(
        root.join(DATA_DIR)
            .join(Product::Tatami.name())
            .join("config"),
    )
}

/// `data/tatami/state`, whether or not it exists.
pub fn tatami_state_dir() -> Option<PathBuf> {
    tatami_state_dir_in(&System)
}

/// [`tatami_state_dir`] with the environment given.
pub fn tatami_state_dir_in(env: &dyn Env) -> Option<PathBuf> {
    Some(data_dir_in(env, Product::Tatami)?.join("state"))
}

/// `$XDG_RUNTIME_DIR/tatami`, else `data/tatami/run`:
/// [`run_dir`]`(Product::Tatami)`.
pub fn tatami_run_dir() -> Option<PathBuf> {
    tatami_run_dir_in(&System)
}

/// [`tatami_run_dir`] with the environment given.
pub fn tatami_run_dir_in(env: &dyn Env) -> Option<PathBuf> {
    run_dir_in(env, Product::Tatami)
}

// ---------------------------------------------------------------------------
// The Keychain account rule

/// Whether `dir` is the user's real folder for `p`, whose store key is filed
/// under the plain account (`db-key`). True only when:
///
/// - `override_set` is false (the caller passes whether its own override
///   variable is set: `PLY_STATE_DIR`, `KLUDGE_DB_PATH`, `ISSEI_HOME`,
///   `PLUCK_HOME`, `ERMINE_DIR`);
/// - `$KLUG_HOME` is not set at all (an empty value counts as set);
/// - the password database knows this uid's home; and
/// - `dir`, made [`canonical`], is the canonical `<passwd home>/<old folder>`
///   ([`Product::legacy_home_relative`]) or
///   `<passwd home>/.klugutils/data/<name>`.
///
/// `$HOME` and the `XDG_*` variables never make a folder real: a scratch run
/// that sets them gets a hashed account. This is the rule every product
/// applies today to its old folder (products/ply/crates/ply-daemon/src/
/// keystore.rs `account_for`, products/kludge/crates/kludge-storage/src/
/// key.rs `account_for`, products/issei/src/db/key.rs `account_for`,
/// products/pluck/src/paths.rs `dir_tag`, products/ermine/crates/ermine-app/
/// src/store.rs `account_for`), extended to the new folder.
pub fn is_real_dir(p: Product, dir: &Path, override_set: bool) -> bool {
    is_real_dir_in(&System, p, dir, override_set)
}

/// [`is_real_dir`] with the environment given.
pub fn is_real_dir_in(env: &dyn Env, p: Product, dir: &Path, override_set: bool) -> bool {
    if override_set || env.var_os(ROOT_ENV).is_some() {
        return false;
    }
    let Some(home) = env.passwd_home() else {
        return false;
    };
    let canon = canonical(dir);
    let new = home.join(ROOT_DIR).join(DATA_DIR).join(p.name());
    let old = p.legacy_home_relative().map(|rel| home.join(rel));
    old.into_iter()
        .chain(std::iter::once(new))
        .any(|real| canonical(&real) == canon)
}

/// The Keychain account for the store in `dir`: `base` (`db-key`, or
/// Ermine's `cookies`) when [`is_real_dir`], else
/// [`hashed_account`]`(base, canonical(dir))`.
pub fn key_account(p: Product, base: &str, dir: &Path, override_set: bool) -> String {
    key_account_in(&System, p, base, dir, override_set)
}

/// [`key_account`] with the environment given.
pub fn key_account_in(
    env: &dyn Env,
    p: Product,
    base: &str,
    dir: &Path,
    override_set: bool,
) -> String {
    if is_real_dir_in(env, p, dir, override_set) {
        return base.to_string();
    }
    hashed_account(base, &canonical(dir))
}

/// `<base>-<first 12 hex digits of sha256(path's bytes)>`, the path taken as
/// given (pass a [`canonical`] one). The products' formula: sha256 of
/// `as_os_str().as_encoded_bytes()`, the first six bytes in lowercase hex.
pub fn hashed_account(base: &str, canonical_dir: &Path) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(canonical_dir.as_os_str().as_encoded_bytes());
    let hex: String = digest.iter().take(6).map(|b| format!("{b:02x}")).collect();
    format!("{base}-{hex}")
}

/// `path` absolute (joined to the current dir when relative) with every
/// symlink resolved (`/tmp` is `/private/tmp` on macOS), also before it
/// exists: its nearest existing ancestor resolved and the rest appended.
/// For an existing folder this is `std::fs::canonicalize`. Ermine's
/// `canonical` (products/ermine/crates/ermine-app/src/store.rs); the other
/// four products hash a folder that does not exist yet as given.
pub fn canonical(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mut rest = Vec::new();
    let mut at = abs.as_path();
    loop {
        if let Ok(c) = std::fs::canonicalize(at) {
            return rest.iter().rev().fold(c, |p, part| p.join(part));
        }
        match (at.parent(), at.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_os_string());
                at = parent;
            }
            _ => return abs,
        }
    }
}

// ---------------------------------------------------------------------------
// The shared recovery recipient

/// The age recovery recipient's file, `<root>/recovery.pub`, whether or not
/// it exists (`klug check` copies the old one there). Never
/// [`legacy_recovery_pub`]. `DHISHUMB_RECOVERY_PUB` stays in front, in each
/// product (whose handling of an empty value differs).
pub fn recovery_pub() -> Option<PathBuf> {
    recovery_pub_in(&System)
}

/// [`recovery_pub`] with the environment given.
pub fn recovery_pub_in(env: &dyn Env) -> Option<PathBuf> {
    Some(root_in(env)?.join(RECOVERY_PUB_FILE))
}

/// `$HOME/.config/dhishumb/recovery.pub` (`$HOME` not empty), where Ply,
/// Kludge, Issei, Pluck and Ermine read it before the move, and where
/// `klug check` copies it from when the root has none
/// (products/kludge/crates/kludge-storage/src/recovery.rs `recipient_path`).
pub fn legacy_recovery_pub() -> Option<PathBuf> {
    legacy_recovery_pub_in(&System)
}

/// [`legacy_recovery_pub`] with the environment given.
pub fn legacy_recovery_pub_in(env: &dyn Env) -> Option<PathBuf> {
    Some(
        PathBuf::from(var_nonempty(env, "HOME")?)
            .join(".config")
            .join("dhishumb")
            .join(RECOVERY_PUB_FILE),
    )
}

#[cfg(test)]
mod tests;
