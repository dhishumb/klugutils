//! The command line. The verbs Pluck uses are a contract (all JSON on
//! stdout; exit 0 ok, 1 not found, 2 usage, 3 locked or no key):
//!
//! - `yoink ls --json`: `[{id, title, username, url, category, tags,
//!   updated_at, fields}]`, no secrets. `fields` (2.0.1) names the
//!   non-empty fields the entry has, never their values: any of
//!   `password, username, url, notes, card.holder, card.number,
//!   card.expiry, card.cvv`, in that order, each a name `reveal --field`
//!   takes;
//! - `yoink get <query> --json`: the same, filtered by the query;
//! - `yoink reveal <id> --field password|username|url|notes|title|card.holder|card.number|card.expiry|card.cvv`:
//!   one value on stdout, no newline, never in argv or a log;
//! - `yoink gen [--length N] [--no-symbols]`: one password;
//!   `--save <title> [--username u] [--url u]` also stores it as a new
//!   login and prints `{"id": …}` on stderr;
//! - `yoink store unlock | status --json | recover`.
//!
//! A 1.x vault's master password (`migrate`, and `store unlock` migrating
//! first) is asked twice at a terminal, and two different answers are exit
//! 2 with nothing changed; with `--password-stdin` or no terminal it is one
//! line of stdin.

use crate::clipboard;
use crate::ops::{self, Unlocked};
use crate::session::{self, Access, Session};
use crate::storage::Layout;
use clap::{Args, Parser, Subcommand};
use std::io::{self, BufRead, IsTerminal, Write};
use std::time::Duration;
use yoink_core::{
    Error, Result,
    generator::{self, Spec},
    model::{Category, Entry},
    recovery,
};
use zeroize::Zeroizing;

#[derive(Debug, Parser)]
#[command(name = "yoink", version, about = "Local password manager — TUI + CLI")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Cmd>,
    /// When the key is not in this machine's keystore (none here), read the
    /// transfer password from one line of stdin instead of failing.
    #[arg(long, global = true)]
    pub password_stdin: bool,
}

#[derive(Debug, Subcommand)]
pub enum Cmd {
    /// Create a new empty vault (asks for a transfer password).
    Init,
    /// Use a vault.db from another machine (its vault.key beside it): asks
    /// its transfer password once and keeps the key in this machine's
    /// keystore.
    Adopt(AdoptArgs),
    /// List entries, optionally filtered by category.
    Ls(LsArgs),
    /// Find entries matching a query (title / username / url / tag).
    Get(GetArgs),
    /// Print one field of one entry (no newline): for programs (Pluck).
    Reveal(RevealArgs),
    /// Add a new entry interactively.
    Add(AddArgs),
    /// Remove an entry by id prefix.
    Rm(RmArgs),
    /// Generate a password to stdout (--save also stores it as a login).
    Gen(GenArgs),
    /// Import logins from a Google Password Manager / Chrome CSV export.
    Import(ImportArgs),
    /// Print where the vault is and check it is a yoink vault (asks for no password).
    Path,
    /// Move a Yoink 1.x vault (vault.yoink) to 2.0's vault.db + vault.key
    /// (asks its master password twice at a terminal).
    Migrate,
    /// The vault key on this machine.
    Store {
        #[command(subcommand)]
        cmd: StoreCmd,
    },
    /// The transfer password.
    Password {
        #[command(subcommand)]
        cmd: PasswordCmd,
    },
    /// Serve this vault, read-only, to the tailnet devices in config.toml's
    /// [serve] devices, on this machine's Tailscale address only (for a
    /// systemd user service; holds no key).
    Serve,
    /// This machine as a read-only replica of the vault another tailnet
    /// machine serves (yoink serve there).
    Replica {
        #[command(subcommand)]
        cmd: ReplicaCmd,
    },
    /// Give the vault a new database key (asks the transfer password, which
    /// stays the same). Every replica must join again.
    Rekey,
    /// The TUI's keys, from the table its help and footers are built from
    /// (reads no vault and no key).
    Keys(KeysArgs),
    /// The clipboard helper `--copy` and the TUI start (macOS, Linux),
    /// which holds a copy (the text on stdin) after yoink exits and clears
    /// it after `secs`, at most 24 h (see `clipboard`). Not for people.
    #[command(hide = true, name = "serve-clipboard")]
    ServeClipboard { secs: u64 },
}

#[derive(Debug, Subcommand)]
pub enum StoreCmd {
    /// Let this build read the vault key (the Keychain may ask once:
    /// Always Allow). With no key in the keystore, asks the transfer
    /// password once and puts the key there. Migrates a 1.x vault first
    /// (its master password, twice at a terminal).
    Unlock,
    /// How the vault is kept: `{store, exists, encrypted, account, key,
    /// entries, recovery, …}` with --json.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Put the vault key back into this machine's keystore from the sealed
    /// recovery copy (db-key.age), with the recovery secret (asked on a
    /// terminal; one line on stdin otherwise).
    Recover {
        /// `{"account","changed"}`.
        #[arg(long)]
        json: bool,
    },
    /// Seal the vault key to the recovery recipient; --check only reports.
    Seal {
        #[arg(long)]
        check: bool,
        /// `{"recovery","recipient","sealed_to","blob"}`.
        #[arg(long)]
        json: bool,
    },
    /// For the installer: the data folder, the vault, the account, one
    /// `name: value` a line. Reads no key.
    #[command(hide = true)]
    Where,
}

#[derive(Debug, Subcommand)]
pub enum ReplicaCmd {
    /// Become a replica of HOST's vault (its tailnet name, or name:port):
    /// pulls it, asks its transfer password once and keeps its key in this
    /// machine's keystore.
    Join {
        host: String,
        /// Replace this machine's own vault (kept aside, never deleted).
        #[arg(long)]
        replace: bool,
    },
    /// Fetch the master's vault when it changed.
    Pull {
        /// `{"pulled": bool, "entries", "replica_of", "as_of", …}`.
        #[arg(long)]
        json: bool,
    },
    /// Whose replica this is and as of when (asks the network nothing).
    Status {
        /// `{"replica_of","as_of","pulled_at","entries_pulled"}`.
        #[arg(long)]
        json: bool,
    },
    /// Stop being a replica: the copy here and its vault.key are deleted.
    Leave,
}

#[derive(Debug, Subcommand)]
pub enum PasswordCmd {
    /// Re-wrap the vault key under a new transfer password (the database
    /// is unchanged; the old password stops working).
    Change,
}

#[derive(Debug, Args)]
pub struct AdoptArgs {
    /// Path to a vault.db (with vault.key beside it). Supports `~/`.
    pub path: String,
    /// Use the file where it is instead of copying it into the data folder.
    #[arg(long)]
    pub in_place: bool,
}

#[derive(Debug, Args)]
pub struct LsArgs {
    /// Limit to a category: login, card, note.
    #[arg(long)]
    pub category: Option<String>,
    /// `[{id, title, username, url, category, tags, updated_at, fields}]`
    /// (`fields`: the names of the non-empty fields, never their values).
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct GetArgs {
    pub query: String,
    /// Copy the matched password to the clipboard instead of printing.
    #[arg(long, short)]
    pub copy: bool,
    /// Print password to stdout (default redacts).
    #[arg(long)]
    pub show: bool,
    /// The matches as `ls --json` prints them (exit 1 when none).
    #[arg(long, conflicts_with_all = ["copy", "show"])]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct RevealArgs {
    /// The entry's id, or a unique prefix of it.
    pub id: String,
    /// password, username, url, notes, title, card.holder, card.number,
    /// card.expiry or card.cvv.
    #[arg(long, default_value = "password")]
    pub field: String,
}

#[derive(Debug, Args)]
pub struct AddArgs {
    /// login | card | note (default: login)
    #[arg(long, default_value = "login")]
    pub category: String,
}

#[derive(Debug, Args)]
pub struct RmArgs {
    /// UUID or unique prefix.
    pub id: String,
}

#[derive(Debug, Args)]
pub struct GenArgs {
    /// Output format: password | hex | base64 | alnum
    #[arg(long, default_value = "password")]
    pub format: String,
    #[arg(long, default_value_t = 20)]
    pub length: usize,
    #[arg(long)]
    pub no_symbols: bool,
    #[arg(long)]
    pub no_digits: bool,
    #[arg(long)]
    pub no_upper: bool,
    /// Also store it as a new login with this title; `{"id": …}` on stderr.
    #[arg(long, value_name = "TITLE")]
    pub save: Option<String>,
    /// The new login's username (with --save).
    #[arg(long, requires = "save")]
    pub username: Option<String>,
    /// The new login's URL (with --save).
    #[arg(long, requires = "save")]
    pub url: Option<String>,
}

#[derive(Debug, Args)]
pub struct ImportArgs {
    /// Path to the CSV exported from passwords.google.com or
    /// chrome://password-manager/settings (Edge and Brave use the same layout). Supports `~/`.
    pub file: String,
    /// Parse and report what would be imported, but don't touch the vault.
    #[arg(long)]
    pub dry_run: bool,
    /// Tag every imported entry so you can find them later (e.g. --tag google).
    #[arg(long)]
    pub tag: Option<String>,
    /// Import rows even when an identical credential already exists in the vault.
    #[arg(long)]
    pub allow_duplicates: bool,
    /// Delete the CSV after a successful import. It holds your passwords in plaintext.
    #[arg(long)]
    pub delete: bool,
}

#[derive(Debug, Args)]
pub struct KeysArgs {
    /// `{"schema":1,"product":"yoink","keys":[{keys, what, topic, section}]}`.
    #[arg(long, conflicts_with = "tsv")]
    pub json: bool,
    /// `keys<TAB>what<TAB>topic<TAB>section`, a header line first.
    #[arg(long)]
    pub tsv: bool,
    /// Keep the rows holding every word (any case; exit 1 when none do).
    pub query: Vec<String>,
}

/// `yoink keys`: the rows `args` asks for, as text, JSON or TSV; `None`
/// when a query keeps nothing.
pub fn keys_out(args: &KeysArgs) -> Option<String> {
    let help = crate::keys::help().filter(&args.query.join(" "));
    if help.is_empty() {
        return None;
    }
    Some(if args.json {
        help.to_json("yoink") + "\n"
    } else if args.tsv {
        help.to_tsv()
    } else {
        help.render(usize::MAX)
    })
}

fn keys(args: KeysArgs) -> Result<()> {
    match keys_out(&args) {
        Some(out) => {
            print!("{out}");
            Ok(())
        }
        None => Err(Error::NotFound),
    }
}

/// How this call may get at the key: a `--json` call, or one with no
/// terminal on stdin (Pluck's), is a program's and never asks.
struct Ctx {
    access: Access,
}

impl Ctx {
    fn new(json: bool, password_stdin: bool) -> Self {
        Ctx {
            access: Access {
                interactive: !json && io::stdin().is_terminal(),
                password_stdin,
            },
        }
    }

    fn open(&self) -> Result<(Layout, Session)> {
        let layout = Layout::discover()?;
        let mut ask = |p: &str| ask_password(p, self.access.password_stdin);
        let s = session::open(&layout, self.access, &mut ask)?;
        Ok((layout, s))
    }
}

pub fn run(cmd: Cmd, password_stdin: bool) -> Result<()> {
    match cmd {
        Cmd::Init => init(),
        Cmd::Adopt(a) => adopt(a),
        Cmd::Ls(a) => ls(a, password_stdin),
        Cmd::Get(a) => get(a, password_stdin),
        Cmd::Reveal(a) => reveal(a, password_stdin),
        Cmd::Add(a) => add(a, password_stdin),
        Cmd::Rm(a) => rm(a, password_stdin),
        Cmd::Gen(a) => generate(a, password_stdin),
        Cmd::Import(a) => import(a, password_stdin),
        Cmd::Path => path(),
        Cmd::Migrate => migrate(password_stdin),
        Cmd::Store { cmd } => store_cmd(cmd, password_stdin),
        Cmd::Password {
            cmd: PasswordCmd::Change,
        } => change_password(),
        Cmd::Serve => crate::serve::serve(&Layout::discover()?, crate::serve::tailnet()),
        Cmd::Replica { cmd } => replica_cmd(cmd, password_stdin),
        Cmd::Rekey => rekey(password_stdin),
        Cmd::Keys(a) => keys(a),
        Cmd::ServeClipboard { secs } => clipboard::serve(secs),
    }
}

fn replica_cmd(cmd: ReplicaCmd, password_stdin: bool) -> Result<()> {
    use crate::replica::{self, Pulled};
    let l = Layout::discover()?;
    match cmd {
        ReplicaCmd::Join { host, replace } => {
            let mut ask = |p: &str| read_secret(p);
            let j = replica::join(&l, &host, replace, &mut ask)?;
            if let Some(aside) = &j.kept_aside {
                println!(
                    "This machine's own vault is kept aside in {} (vault.db, vault.key; open it again with its own transfer password).",
                    aside.display()
                );
            }
            if let Some(p) = &j.left_in_place {
                println!(
                    "The vault this machine used in place, {}, is left where it is.",
                    p.display()
                );
            }
            println!(
                "Joined {}: a read-only replica, {} entries at {}.",
                j.host,
                j.entries,
                l.dir.join(crate::storage::DB_FILE).display()
            );
            match j.via {
                session::Via::Keystore => println!(
                    "The key is in this machine's {} (account {}). Edits happen on {}; yoink replica pull fetches them (the TUI does at start and every 5 minutes).",
                    l.keyring.store.noun(),
                    l.keyring.account,
                    j.host
                ),
                session::Via::Password => println!(
                    "No keystore here: the transfer password unlocks the copy each run. Edits happen on {}; yoink replica pull fetches them.",
                    j.host
                ),
            }
            Ok(())
        }
        ReplicaCmd::Pull { json } => {
            if l.replica_of().is_none() {
                return Err(Error::Usage(
                    "this machine is not a replica (yoink replica join <host>)".into(),
                ));
            }
            let (l, s) = Ctx::new(json, password_stdin).open()?;
            let host = l.replica_of().unwrap_or_default().to_string();
            let name = host.split(':').next().unwrap_or(&host).to_string();
            let pulled = replica::pull(&l, &s.key)?;
            let mem = replica::Remembered::load(&l.dir);
            if json {
                let mut v = replica::status_json(&l);
                v["pulled"] = serde_json::json!(matches!(pulled, Pulled::Updated { .. }));
                println!("{v}");
                return Ok(());
            }
            match pulled {
                Pulled::Current => println!(
                    "up to date with {name} (as of {})",
                    replica::shown(mem.checked_at)
                ),
                Pulled::Updated { entries } => println!(
                    "pulled: {entries} entries from {name} (as of {})",
                    replica::shown(mem.checked_at)
                ),
            }
            Ok(())
        }
        ReplicaCmd::Status { json } => {
            if json {
                println!("{}", replica::status_json(&l));
                return Ok(());
            }
            match l.replica_of() {
                Some(host) => {
                    let mem = replica::Remembered::load(&l.dir);
                    let name = host.split(':').next().unwrap_or(host);
                    println!("replica of {host}: read-only; edits happen on {name}");
                    println!("copy: {}", l.db.display());
                    println!(
                        "as of {} (when {name} last answered); last change pulled {}{}",
                        replica::shown(mem.checked_at),
                        replica::shown(mem.pulled_at),
                        mem.entries
                            .map(|n| format!(", {n} entries"))
                            .unwrap_or_default()
                    );
                }
                None => {
                    println!("not a replica: this machine's vault is its own");
                    let d = &l.config.serve.devices;
                    println!(
                        "yoink serve here serves {} on port {}",
                        if d.is_empty() {
                            "nobody ([serve] devices is empty)".to_string()
                        } else {
                            d.join(", ")
                        },
                        l.config.serve.port()
                    );
                }
            }
            Ok(())
        }
        ReplicaCmd::Leave => {
            let host = replica::leave(&l)?;
            println!(
                "Left {host}: the copy and its vault.key are deleted, and this machine is not a replica any more. The key stays in this machine's {} (account {}) until yoink init or yoink replica join replaces it.",
                l.keyring.store.noun(),
                l.keyring.account
            );
            Ok(())
        }
    }
}

fn rekey(password_stdin: bool) -> Result<()> {
    let l = Layout::discover()?;
    l.refuse_if_replica("rekey")?;
    let (l, s) = Ctx::new(false, password_stdin).open()?;
    let pw = read_secret("Transfer password: ")?;
    let via = crate::replica::rekey(&l, &s, &pw)?;
    println!(
        "Rekeyed: the vault has a new key; vault.key is re-wrapped with the same transfer password."
    );
    if via == session::Via::Keystore {
        println!(
            "The new key is in this machine's {} (account {}).",
            l.keyring.store.noun(),
            l.keyring.account
        );
    }
    println!(
        "Every replica must join again (yoink replica join <this machine>); their old copies do not open with the new key."
    );
    Ok(())
}

/// A secret, never from argv or env: from the terminal with echo off when
/// stdin is one, else one line of stdin. Nothing to read is exit 3.
pub fn read_secret(prompt: &str) -> Result<Zeroizing<String>> {
    if io::stdin().is_terminal() {
        return rpassword::prompt_password(prompt)
            .map(Zeroizing::new)
            .map_err(Error::Io);
    }
    let mut line = Zeroizing::new(String::new());
    io::stdin().lock().read_line(&mut line)?;
    let trimmed = line.strip_suffix('\n').unwrap_or(&line);
    let trimmed = trimmed.strip_suffix('\r').unwrap_or(trimmed);
    if trimmed.is_empty() {
        return Err(Error::Locked(
            "no terminal to ask for a password, and nothing on stdin".into(),
        ));
    }
    Ok(Zeroizing::new(trimmed.to_string()))
}

/// The transfer password for a session: the terminal, or stdin with
/// `--password-stdin`.
fn ask_password(prompt: &str, password_stdin: bool) -> Result<Zeroizing<String>> {
    if !io::stdin().is_terminal() && !password_stdin {
        return Err(Error::Locked(
            "the transfer password is needed and there is no terminal (pass --password-stdin)"
                .into(),
        ));
    }
    read_secret(prompt)
}

/// Whether a migration asks the 1.x master password twice: at a terminal,
/// unless `--password-stdin` says one line is coming.
fn confirm_master(password_stdin: bool) -> bool {
    io::stdin().is_terminal() && !password_stdin
}

/// A new password, asked twice on a terminal (once from stdin).
fn new_password(prompt: &str, again: &str) -> Result<Zeroizing<String>> {
    let first = read_secret(prompt)?;
    if io::stdin().is_terminal() && *read_secret(again)? != *first {
        return Err(Error::Usage("the two passwords differ".into()));
    }
    ops::check_new_password(&first)?;
    Ok(first)
}

/// Debug builds only: the failure a test asks the migration for.
fn migrate_fail_at() -> Option<String> {
    if cfg!(debug_assertions) {
        std::env::var("YOINK_MIGRATE_FAIL_AT")
            .ok()
            .filter(|s| !s.is_empty())
    } else {
        None
    }
}

fn path() -> Result<()> {
    let l = Layout::discover()?;
    match l.state() {
        crate::storage::State::Legacy(p) => {
            println!("{}", p.display());
            crate::storage::check_vault_file(&p)
        }
        _ => {
            println!("{}", l.db.display());
            crate::storage::check_vault_file(&l.db)
        }
    }
}

fn init() -> Result<()> {
    let l = Layout::discover()?;
    // Before the password is asked.
    ops::refuse_init_on_replica(&l)?;
    let pw = new_password(
        "Choose a transfer password: ",
        "Confirm the transfer password: ",
    )?;
    let s = ops::init(&l, &pw)?;
    println!("Created vault at {}", l.db.display());
    match s.via {
        session::Via::Keystore => println!(
            "The key is in this machine's {} (account {}); the transfer password opens vault.db + vault.key on another machine (yoink adopt).",
            l.keyring.store.noun(),
            l.keyring.account
        ),
        session::Via::Password => {
            println!("No keystore here: the transfer password unlocks the vault each run.")
        }
    }
    Ok(())
}

fn adopt(args: AdoptArgs) -> Result<()> {
    let l = Layout::discover()?;
    l.refuse_if_replica("adopt")?;
    let src = expand_tilde(&args.path);
    let pw = read_secret("Transfer password of that vault: ")?;
    let s = ops::adopt(&l, &src, args.in_place, &pw)?;
    let l = Layout::discover()?;
    println!(
        "Adopted {} ({} entries) at {}",
        src.display(),
        s.store.count()?,
        l.db.display()
    );
    if s.via == session::Via::Keystore {
        println!(
            "The key is in this machine's {} (account {}).",
            l.keyring.store.noun(),
            l.keyring.account
        );
    }
    Ok(())
}

fn migrate(password_stdin: bool) -> Result<()> {
    let l = Layout::discover()?;
    l.refuse_if_replica("migrate")?;
    if l.legacy().is_none() {
        if l.state() == crate::storage::State::Ready {
            println!(
                "Nothing to migrate: {} is Yoink 2's already.",
                l.db.display()
            );
            return Ok(());
        }
        return Err(Error::Missing(format!(
            "nothing to migrate: no 1.x vault at {}",
            l.dir.join(crate::storage::LEGACY_FILE).display()
        )));
    }
    let pw = ops::ask_master(&mut |p| read_secret(p), confirm_master(password_stdin))?;
    let fail = migrate_fail_at();
    let m = ops::migrate(&l, &pw, fail.as_deref())?;
    let l = Layout::discover()?;
    println!(
        "Migrated {} entries to {} (and {}).",
        m.entries,
        l.db.display(),
        l.key_file.display()
    );
    println!("The 1.x vault is kept as {}.", m.kept.display());
    println!(
        "Your master password is now the transfer password: it opens vault.db + vault.key on another machine."
    );
    if m.memory_only {
        println!("No keystore here: the transfer password unlocks the vault each run.");
    }
    Ok(())
}

fn change_password() -> Result<()> {
    let l = Layout::discover()?;
    l.refuse_if_replica("password change")?;
    let current = read_secret("Current transfer password: ")?;
    let new = new_password(
        "New transfer password: ",
        "Confirm the new transfer password: ",
    )?;
    ops::change_password(&l, &current, &new)?;
    println!(
        "Transfer password changed ({} re-wrapped; vault.db unchanged).",
        l.key_file.display()
    );
    Ok(())
}

fn store_cmd(cmd: StoreCmd, password_stdin: bool) -> Result<()> {
    let l = Layout::discover()?;
    match cmd {
        StoreCmd::Unlock => {
            let fail = migrate_fail_at();
            // The one command that may put up the keystore's unlock dialog
            // on Linux, and only with someone at the terminal.
            if io::stdin().is_terminal() {
                yoink_core::key::allow_unlock_dialog(true);
            }
            let mut ask = |p: &str| read_secret(p);
            match ops::unlock(
                &l,
                &mut ask,
                confirm_master(password_stdin),
                fail.as_deref(),
            )? {
                Unlocked::NoVault => println!(
                    "no vault yet at {}: nothing to unlock (yoink init makes one)",
                    l.db.display()
                ),
                Unlocked::Already { entries } => println!(
                    "unlocked: this build of yoink reads the vault key (account {}, {entries} entries)",
                    l.keyring.account
                ),
                Unlocked::Stored { entries } => println!(
                    "unlocked: the vault key is in this machine's {} now (account {}, {entries} entries)",
                    l.keyring.store.noun(),
                    l.keyring.account
                ),
            }
            Ok(())
        }
        StoreCmd::Status { json } => {
            let v = ops::status_json(&l);
            if json {
                println!("{v}");
            } else {
                let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
                let none_yet = if v["exists"] == true {
                    ""
                } else {
                    " (none yet)"
                };
                println!("vault: {}{none_yet}", s("store"));
                if let Some(line) = crate::replica::as_of_line(&l) {
                    println!("{line} (read-only; yoink replica status says more)");
                }
                if let Some(c) = v["cipher"].as_str() {
                    println!("cipher: SQLCipher {c}");
                }
                println!(
                    "key: {}, service {}, account {}: {}",
                    s("keystore"),
                    s("service"),
                    s("account"),
                    s("key")
                );
                if let Some(e) = v["error"].as_str() {
                    println!("  {e}");
                }
                if let Some(n) = v["entries"].as_u64() {
                    println!("entries: {n}");
                }
                for (name, key) in [
                    ("idle auto-lock", "idle_lock"),
                    ("clipboard clear", "clipboard_clear"),
                ] {
                    if let Some(line) = timeout_line(name, &v, key) {
                        println!("{line}");
                    }
                }
                println!("vault.key: {}", v["key_file"].as_str().unwrap_or("none"));
                if let Some(p) = v["legacy"].as_str() {
                    println!("1.x vault still to migrate: {p} (yoink migrate)");
                }
                println!("{}", recovery::status(&l.store_dir()).line());
            }
            Ok(())
        }
        StoreCmd::Recover { json } => {
            let secret = read_secret("Recovery secret (AGE-SECRET-KEY-1...): ")?;
            if !secret.trim().starts_with("AGE-SECRET-KEY-1") {
                return Err(Error::Usage(
                    "store recover: not an age secret key (AGE-SECRET-KEY-1...)".into(),
                ));
            }
            l.require_vault()?;
            let r = recovery::recover(&l.store_dir(), &l.db, &l.keyring, &secret)?;
            if json {
                println!(
                    "{}",
                    serde_json::json!({"account": r.account, "changed": r.changed})
                );
            } else if r.changed {
                println!(
                    "recovered: the vault key is in this machine's {} (account {})",
                    l.keyring.store.noun(),
                    r.account
                );
            } else {
                println!("recovered: nothing to do, this machine's key already opens the vault");
            }
            Ok(())
        }
        StoreCmd::Seal { check, json } => {
            if !check {
                if recovery::recipient().is_none() {
                    return Err(Error::Missing(format!(
                        "store seal: no recovery key (put its public half in {})",
                        recovery::recipient_path_shown()
                    )));
                }
                let ctx = Ctx::new(json, false);
                let (l, s) = ctx.open()?;
                recovery::seal(&l.store_dir(), &s.key)?;
            }
            let st = recovery::status(&l.store_dir());
            if json {
                println!("{}", st.json());
            } else {
                println!("{}", st.line());
            }
            Ok(())
        }
        StoreCmd::Where => {
            for (k, v) in ops::where_lines(&l) {
                println!("{k}: {v}");
            }
            Ok(())
        }
    }
}

/// `store status`'s line for one timeout: in effect, and as set when that
/// was held to 24 h.
fn timeout_line(name: &str, v: &serde_json::Value, key: &str) -> Option<String> {
    let now = v[format!("{key}_secs")].as_u64()?;
    let set = v[format!("{key}_set_secs")].as_u64().unwrap_or(now);
    Some(if set > now {
        format!("{name}: {now}s (set to {set}s, held to 24 h at most)")
    } else {
        format!("{name}: {now}s")
    })
}

fn expand_tilde(s: &str) -> std::path::PathBuf {
    if let Some(stripped) = s.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return std::path::PathBuf::from(home).join(stripped);
    }
    std::path::PathBuf::from(s)
}

fn prompt(label: &str) -> Result<String> {
    print!("{label}");
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    Ok(line.trim_end().to_string())
}

fn parse_category(s: &str) -> Category {
    match s.to_lowercase().as_str() {
        "login" => Category::Login,
        "card" | "credit" | "creditcard" => Category::CreditCard,
        "note" | "securenote" => Category::SecureNote,
        other => Category::Custom(other.to_string()),
    }
}

/// The fields `ls --json` lists in `fields` when an entry has them, in
/// this order: the names `reveal --field` takes, less `title`.
pub const LISTED_FIELDS: [&str; 8] = [
    "password",
    "username",
    "url",
    "notes",
    "card.holder",
    "card.number",
    "card.expiry",
    "card.cvv",
];

/// The names of the non-empty fields `e` has, never their values.
pub fn fields_of(e: &Entry) -> Vec<&'static str> {
    LISTED_FIELDS
        .into_iter()
        .filter(|f| matches!(field_ref(e, f), Ok(Some(v)) if !v.is_empty()))
        .collect()
}

/// One entry as `ls --json` prints it: no secrets, and `fields` names
/// what it has.
pub fn entry_json(e: &Entry) -> serde_json::Value {
    serde_json::json!({
        "id": e.id.to_string(),
        "title": e.title,
        "username": e.username,
        "url": e.url,
        "category": e.category.key(),
        "tags": e.tags,
        "updated_at": e.updated_at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "fields": fields_of(e),
    })
}

fn print_json_list(entries: &[&Entry]) {
    let v: Vec<_> = entries.iter().map(|e| entry_json(e)).collect();
    println!("{}", serde_json::Value::Array(v));
}

fn ls(args: LsArgs, password_stdin: bool) -> Result<()> {
    let (_, s) = Ctx::new(args.json, password_stdin).open()?;
    let entries = s.store.entries()?;
    let filter = args.category.as_deref().map(parse_category);
    let shown: Vec<&Entry> = entries
        .iter()
        .filter(|e| filter.as_ref().is_none_or(|c| &e.category == c))
        .collect();
    if args.json {
        print_json_list(&shown);
        return Ok(());
    }
    for e in shown {
        let short = &e.id.to_string()[..8];
        let user = e.username.as_deref().unwrap_or("-");
        println!(
            "{}  {:<12}  {:<28}  {}",
            short,
            e.category.label(),
            e.title,
            user
        );
    }
    Ok(())
}

fn get(args: GetArgs, password_stdin: bool) -> Result<()> {
    let (_, s) = Ctx::new(args.json, password_stdin).open()?;
    let entries = s.store.entries()?;
    let matches: Vec<&Entry> = entries.iter().filter(|e| e.matches(&args.query)).collect();
    if args.json {
        print_json_list(&matches);
        if matches.is_empty() {
            return Err(Error::Missing(format!("nothing matches {:?}", args.query)));
        }
        return Ok(());
    }
    if matches.is_empty() {
        return Err(Error::NotFound);
    }
    if matches.len() > 1 && !args.copy {
        for e in &matches {
            let short = &e.id.to_string()[..8];
            println!("{}  {}  {}", short, e.category.label(), e.title);
        }
        return Ok(());
    }
    let e = matches[0];
    if args.copy {
        let secs = s.store.settings()?.clipboard_clear_effective_secs();
        clipboard::copy_with_autoclear(&e.password, Duration::from_secs(secs))?;
        println!("Copied password for {} (clears in {secs}s)", e.title);
    } else if args.show {
        println!("{}", e.password);
    } else {
        println!("title:    {}", e.title);
        if let Some(u) = &e.username {
            println!("username: {u}");
        }
        if let Some(u) = &e.url {
            println!("url:      {u}");
        }
        println!("password: <hidden — pass --show or --copy>");
    }
    Ok(())
}

/// The entry whose id is `id` or starts with it (one only).
fn find_by_id<'a>(entries: &'a [Entry], id: &str) -> Result<&'a Entry> {
    let id = id.trim().to_lowercase();
    if id.is_empty() {
        return Err(Error::Usage("an entry id is needed".into()));
    }
    let hits: Vec<&Entry> = entries
        .iter()
        .filter(|e| e.id.to_string().starts_with(&id))
        .collect();
    match hits.len() {
        1 => Ok(hits[0]),
        0 => Err(Error::Missing(format!("no entry with id {id}"))),
        n => Err(Error::Missing(format!(
            "{n} entries start with {id}; give more of the id"
        ))),
    }
}

/// The value of `field` in `e`; `None` when the entry has none.
pub fn field_of(e: &Entry, field: &str) -> Result<Option<String>> {
    Ok(field_ref(e, field)?.map(str::to_owned))
}

/// [`field_of`], borrowed: no copy of the value is made.
fn field_ref<'a>(e: &'a Entry, field: &str) -> Result<Option<&'a str>> {
    let card = |f: fn(&yoink_core::model::CardFields) -> &Option<String>| {
        e.card.as_ref().and_then(|c| f(c).as_deref())
    };
    Ok(match field {
        "password" => Some(e.password.as_str()).filter(|p| !p.is_empty()),
        "username" => e.username.as_deref(),
        "url" => e.url.as_deref(),
        "notes" => e.notes.as_deref(),
        "title" => Some(e.title.as_str()),
        "card.holder" => card(|c| &c.holder),
        "card.number" => card(|c| &c.number),
        "card.expiry" => card(|c| &c.expiry),
        "card.cvv" => card(|c| &c.cvv),
        other => {
            return Err(Error::Usage(format!(
                "no field {other:?}: password, username, url, notes, title, card.holder, card.number, card.expiry or card.cvv"
            )));
        }
    })
}

fn reveal(args: RevealArgs, password_stdin: bool) -> Result<()> {
    // The field name first: a usage error needs no key.
    field_of(&Entry::new(Category::Login, ""), &args.field)?;
    let (_, s) = Ctx::new(false, password_stdin).open()?;
    let entries = s.store.entries()?;
    let e = find_by_id(&entries, &args.id)?;
    let value = Zeroizing::new(
        field_of(e, &args.field)?
            .ok_or_else(|| Error::Missing(format!("{} has no {}", e.title, args.field)))?,
    );
    let mut out = io::stdout().lock();
    out.write_all(value.as_bytes())?;
    out.flush()?;
    test_hold();
    Ok(())
}

/// Debug builds: stay alive this long after printing, so a test can look
/// at `ps` while the process is there (`YOINK_TEST_HOLD_MS`).
fn test_hold() {
    if cfg!(debug_assertions)
        && let Some(ms) = std::env::var("YOINK_TEST_HOLD_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
    {
        std::thread::sleep(Duration::from_millis(ms.min(10_000)));
    }
}

/// A replica refuses every edit before anything is opened or asked.
fn refuse_on_replica(what: &str) -> Result<()> {
    Layout::discover()?.refuse_if_replica(what)
}

fn add(args: AddArgs, password_stdin: bool) -> Result<()> {
    refuse_on_replica("add")?;
    let (_, s) = Ctx::new(false, password_stdin).open()?;
    let category = parse_category(&args.category);
    let title = prompt("Title: ")?;
    let mut e = Entry::new(category.clone(), title);
    match category {
        Category::CreditCard => {
            let card = yoink_core::model::CardFields {
                holder: Some(prompt("Cardholder: ")?),
                number: Some(read_secret("Number: ")?.to_string()),
                expiry: Some(prompt("Expiry (MM/YY): ")?),
                cvv: Some(read_secret("CVV: ")?.to_string()),
            };
            e.card = Some(card);
        }
        _ => {
            let user = prompt("Username (blank to skip): ")?;
            if !user.is_empty() {
                e.username = Some(user);
            }
            let url = prompt("URL (blank to skip): ")?;
            if !url.is_empty() {
                e.url = Some(url);
            }
            let secret =
                rpassword::prompt_password("Password (blank to generate): ").map_err(Error::Io)?;
            e.password = if secret.is_empty() {
                generator::generate(Spec::default())
            } else {
                secret
            };
        }
    }
    s.store.put(&e)?;
    println!("Added.");
    Ok(())
}

fn rm(args: RmArgs, password_stdin: bool) -> Result<()> {
    refuse_on_replica("rm")?;
    let (_, s) = Ctx::new(false, password_stdin).open()?;
    let entries = s.store.entries()?;
    let target = find_by_id(&entries, &args.id)?.id;
    s.store.delete(target)?;
    println!("Removed {target}");
    Ok(())
}

fn generate(args: GenArgs, password_stdin: bool) -> Result<()> {
    if args.save.is_some() {
        refuse_on_replica("gen --save")?;
    }
    let format = generator::Format::parse(&args.format)
        .ok_or_else(|| Error::Usage(format!("unknown format: {}", args.format)))?;
    if args.length == 0 || args.length > 1024 {
        return Err(Error::Usage("--length is 1 to 1024".into()));
    }
    let spec = Spec {
        format,
        length: args.length,
        lower: true,
        upper: !args.no_upper,
        digits: !args.no_digits,
        symbols: !args.no_symbols,
    };
    let pw = Zeroizing::new(generator::generate(spec));
    let saved = match &args.save {
        Some(title) => {
            if title.trim().is_empty() {
                return Err(Error::Usage("--save needs a title".into()));
            }
            let (_, s) = Ctx::new(false, password_stdin).open()?;
            let mut e = Entry::new(Category::Login, title.trim());
            e.username = args.username.clone().filter(|u| !u.is_empty());
            e.url = args.url.clone().filter(|u| !u.is_empty());
            e.password = pw.to_string();
            s.store.put(&e)?;
            Some(e.id)
        }
        None => None,
    };
    // A newline only for a person at a terminal: a program gets exactly
    // the password.
    let mut out = io::stdout().lock();
    out.write_all(pw.as_bytes())?;
    if io::stdout().is_terminal() {
        out.write_all(b"\n")?;
    }
    out.flush()?;
    match saved {
        Some(id) => eprintln!("{}", serde_json::json!({ "id": id.to_string() })),
        None => {
            if io::stderr().is_terminal() {
                let bits = generator::entropy_bits(spec);
                eprintln!("~{bits:.0} bits of entropy ({})", format.label());
            }
        }
    }
    Ok(())
}

fn import(args: ImportArgs, password_stdin: bool) -> Result<()> {
    use std::fs;
    use yoink_core::import::{self, ImportOptions};

    if !args.dry_run {
        refuse_on_replica("import")?;
    }
    let path = expand_tilde(&args.file);
    if !path.is_file() {
        return Err(Error::Missing(format!("no file at {}", path.display())));
    }
    // Parse before opening the vault so a bad file fails fast.
    let mut bytes = fs::read(&path)?;
    let (rows, skipped_empty) = import::parse_google_csv(&bytes)?;
    yoink_core::crypto::scrub(&mut bytes);
    if rows.is_empty() {
        println!("Nothing to import: {} rows, all empty.", skipped_empty);
        return Ok(());
    }

    let (l, s) = Ctx::new(false, password_stdin).open()?;
    let v = s.store.load_vault()?;

    let opts = ImportOptions {
        tag: args.tag.clone(),
        allow_duplicates: args.allow_duplicates,
    };
    let report = import::plan(&v, rows, skipped_empty, &opts);

    println!();
    for e in &report.new_entries {
        let user = e.username.as_deref().unwrap_or("-");
        println!("  + {:<32}  {}", e.title, user);
    }
    for d in &report.duplicates {
        println!("  = {d}  (already in vault, skipped)");
    }
    println!();
    println!(
        "{} new, {} duplicate{}, {} empty row{} skipped",
        report.new_entries.len(),
        report.duplicates.len(),
        if report.duplicates.len() == 1 {
            ""
        } else {
            "s"
        },
        report.skipped_empty,
        if report.skipped_empty == 1 { "" } else { "s" },
    );

    if args.dry_run {
        println!("Dry run — vault not modified.");
        return Ok(());
    }
    if report.new_entries.is_empty() {
        println!("Vault not modified.");
    } else {
        let n = report.new_entries.len();
        for e in &report.new_entries {
            s.store.put(e)?;
        }
        println!(
            "Imported {n} entr{} into {}",
            if n == 1 { "y" } else { "ies" },
            l.db.display()
        );
    }

    if args.delete {
        // Best effort: overwrite then unlink. On SSDs / APFS the old
        // blocks may survive regardless, but this beats leaving the
        // plaintext sitting in ~/Downloads.
        let len = fs::metadata(&path).map(|m| m.len()).unwrap_or(0) as usize;
        let _ = fs::write(&path, vec![0u8; len]);
        fs::remove_file(&path)?;
        println!("Deleted {}", path.display());
    } else {
        println!();
        println!(
            "Reminder: {} contains your passwords in plaintext.",
            path.display()
        );
        println!("Delete it (or re-run with --delete) and empty the Trash.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_and_ids() {
        let mut e = Entry::new(Category::CreditCard, "amex");
        e.card = Some(yoink_core::model::CardFields {
            holder: None,
            number: Some("3782".into()),
            expiry: None,
            cvv: Some("1234".into()),
        });
        assert_eq!(
            field_of(&e, "card.number").unwrap().as_deref(),
            Some("3782")
        );
        assert_eq!(field_of(&e, "card.holder").unwrap(), None);
        assert_eq!(field_of(&e, "password").unwrap(), None, "empty is none");
        assert_eq!(field_of(&e, "title").unwrap().as_deref(), Some("amex"));
        assert_eq!(field_of(&e, "pin").unwrap_err().exit_code(), 2);
        let entries = vec![e.clone(), Entry::new(Category::Login, "b")];
        let id = e.id.to_string();
        assert_eq!(find_by_id(&entries, &id[..8]).unwrap().id, e.id);
        assert_eq!(find_by_id(&entries, &id.to_uppercase()).unwrap().id, e.id);
        assert_eq!(find_by_id(&entries, "zzzz").unwrap_err().exit_code(), 1);
        assert_eq!(find_by_id(&entries, "").unwrap_err().exit_code(), 2);
    }

    #[test]
    fn ls_json_has_no_secrets() {
        let mut e = Entry::new(Category::Login, "github");
        e.password = "swordfish".into();
        e.tags = vec!["work".into()];
        let v = entry_json(&e);
        let keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        assert_eq!(
            keys,
            [
                "category",
                "fields",
                "id",
                "tags",
                "title",
                "updated_at",
                "url",
                "username"
            ]
        );
        assert!(!v.to_string().contains("swordfish"));
        assert_eq!(v["category"], "login");
        assert_eq!(v["fields"], serde_json::json!(["password"]));
    }

    #[test]
    fn fields_name_the_non_empty_fields_in_order_and_never_title() {
        let mut e = Entry::new(Category::Login, "site");
        assert!(fields_of(&e).is_empty(), "a bare entry has none");
        e.username = Some(String::new());
        e.notes = Some("n".into());
        e.url = Some("https://x".into());
        e.password = "p".into();
        assert_eq!(fields_of(&e), ["password", "url", "notes"], "empty is none");
        e.card = Some(yoink_core::model::CardFields {
            holder: Some("h".into()),
            number: Some(String::new()),
            expiry: None,
            cvv: Some("1".into()),
        });
        assert_eq!(
            fields_of(&e),
            ["password", "url", "notes", "card.holder", "card.cvv"]
        );
        for f in LISTED_FIELDS {
            assert!(field_of(&e, f).is_ok(), "{f} is a field reveal takes");
        }
    }
}
