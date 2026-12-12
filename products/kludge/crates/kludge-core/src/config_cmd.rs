//! `kludge config list | export | import | edit` — the config documents
//! from the command line.
//!
//! Without a server these open the store directly (and run the same
//! first-start import + seeding the server would). With one running,
//! reads still go straight to the database (SQLite in WAL mode: readers
//! never block, and another process's writes wait on the busy timeout)
//! but a write goes through the server (`ClientMsg::ConfigPut`), so the
//! running server saves it, reloads, and every session sees it.

use std::io::{Read, Write};
use std::sync::Arc;

use color_eyre::eyre::eyre;
use kludge_config::Config;
use kludge_storage::{ConfigStore, KvStore, doc, is_valid_doc};

use crate::config_hub::{self, Overrides};

/// The Settings tab's name, for `kludge config edit` against a server.
const SETTINGS_TAB: &str = "Settings";

/// A store opened for a CLI command.
pub(crate) struct CliStore {
    pub store: ConfigStore,
    /// The database handle the store is over (the env CLI shares it).
    pub kv: Arc<dyn KvStore>,
    /// A server is running: writes must go through it.
    pub server: bool,
}

/// Open the config store for a CLI command. With no server running this
/// also does the server's first-start work (legacy import, defaults), so
/// `kludge config export` right after an upgrade shows the imported text.
pub(crate) fn open_store() -> color_eyre::Result<CliStore> {
    let kv = open_db()?.kv;
    let store = ConfigStore::new(kv.clone());
    let server = crate::server::server_running();
    if !server {
        for line in config_hub::prepare_store(&store, crate::paths::store_data_dir().as_deref()) {
            eprintln!("kludge: {line}");
        }
    }
    Ok(CliStore { store, kv, server })
}

/// Open the database for a CLI command (`kludge_storage::open`), after
/// refusing a home that still holds only a store this build cannot read
/// (`legacy_store`: an empty `kludge.db` must not be created over it).
pub(crate) fn open_db() -> color_eyre::Result<kludge_storage::OpenedStore> {
    crate::legacy_store::refuse_legacy_store()?;
    kludge_storage::open().map_err(|e| eyre!("open the store: {e}"))
}

/// The parsed config for a CLI command (`fetch-models`, `models`): the
/// store's documents with the usual overrides, plus any warning.
pub(crate) fn cli_config() -> color_eyre::Result<(Config, Option<String>)> {
    let cli = open_store()?;
    let snap = config_hub::load_snapshot(&cli.store, &Overrides::from_env());
    Ok(((*snap.config).clone(), snap.warnings.config))
}

pub fn run(args: &[String]) -> color_eyre::Result<()> {
    let sub = args.first().map(String::as_str);
    if matches!(sub, None | Some("--help") | Some("-h") | Some("help")) {
        print_help();
        return Ok(());
    }
    // `export --defaults` reads no store: the built-in text only.
    if sub == Some("export")
        && let Some(text) = defaults_text(&args[1..])
    {
        let mut out = std::io::stdout().lock();
        out.write_all(text?.as_bytes())?;
        out.flush()?;
        return Ok(());
    }
    let cli = open_store()?;
    match (sub, &args[1..]) {
        (Some("list"), []) => {
            for line in list_lines(&cli.store)? {
                println!("{line}");
            }
            Ok(())
        }
        (Some("export"), rest) if rest.len() <= 1 => {
            let name = rest.first().map(String::as_str).unwrap_or(doc::CONFIG);
            let (text, note) = export_with(&cli.store, name, &Overrides::from_env())?;
            if let Some(note) = note {
                eprintln!("{note}");
            }
            let mut out = std::io::stdout().lock();
            out.write_all(text.as_bytes())?;
            out.flush()?;
            Ok(())
        }
        (Some("import"), [name, file]) => {
            let text = if file == "-" {
                let mut t = String::new();
                std::io::stdin().read_to_string(&mut t)?;
                t
            } else {
                std::fs::read_to_string(file).map_err(|e| eyre!("read {file}: {e}"))?
            };
            put(&cli, name, &text)?;
            eprintln!("config: saved `{name}`{}", reload_note(&cli));
            Ok(())
        }
        (Some("bundle"), rest) => bundle_cmd(&cli, rest),
        (Some("edit"), rest) if rest.len() <= 1 => {
            let name = rest.first().map(String::as_str).unwrap_or(doc::CONFIG);
            if cli.server {
                // The in-app editor: a new session with the Settings tab
                // in front. `$EDITOR` stays the no-server path.
                if !is_valid_doc(name) {
                    return Err(eyre!("unknown config document `{name}`"));
                }
                if name != doc::CONFIG {
                    eprintln!("config: opening the Settings tab - pick `{name}` in its tree");
                }
                drop(cli);
                return crate::exit_with(crate::client::run(
                    crate::client::ClientMode::NewWithTab(SETTINGS_TAB.into(), Vec::new()),
                ));
            }
            edit(&cli, name)
        }
        _ => {
            print_help();
            Err(eyre!("config: unknown or malformed subcommand - see above"))
        }
    }
}

/// `config bundle export <file|-> [--http]` / `config bundle import
/// <file|-> [--merge|--replace] [--only config|profiles|http]`.
fn bundle_cmd(cli: &CliStore, args: &[String]) -> color_eyre::Result<()> {
    let mut file: Option<&str> = None;
    let (mut http, mut mode, mut only) = (false, "merge", None::<String>);
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--http" => http = true,
            "--merge" => mode = "merge",
            "--replace" => mode = "replace",
            "--only" => {
                only = Some(
                    it.next()
                        .ok_or_else(|| eyre!("bundle: --only needs config, profiles or http"))?
                        .clone(),
                )
            }
            s if s.starts_with("--") => return Err(eyre!("bundle: unknown flag {s}")),
            s if file.is_none() => file = Some(s),
            s => return Err(eyre!("bundle: unexpected argument {s}")),
        }
    }
    let usage = "config bundle: export <file|-> [--http] | import <file|-> [--merge|--replace] [--only config|profiles|http]";
    let sub = args.first().map(String::as_str);
    let Some(file) = file else {
        print_help();
        return Err(eyre!(usage));
    };
    match sub {
        Some("export") if mode == "merge" && only.is_none() => {
            let text = crate::bundle::export(&cli.kv, http).map_err(|e| eyre!(e))?;
            if file == "-" {
                let mut out = std::io::stdout().lock();
                out.write_all(text.as_bytes())?;
                out.flush()?;
            } else {
                write_private(file, &text)?;
                eprintln!(
                    "config: bundle written to {file} (mode 0600: it holds secrets in plain text)"
                );
            }
            Ok(())
        }
        Some("import") if !http => {
            let opts = crate::bundle::ImportOpts::from_wire(mode, only.as_deref())
                .map_err(|e| eyre!(e))?;
            let text = if file == "-" {
                let mut t = String::new();
                std::io::stdin().read_to_string(&mut t)?;
                t
            } else {
                std::fs::read_to_string(file).map_err(|e| eyre!("read {file}: {e}"))?
            };
            let lines = if cli.server {
                crate::client::bundle_import(&text, mode, only.as_deref())?
            } else {
                crate::bundle::import(&cli.kv, &text, &opts)
                    .map_err(|e| eyre!(e))?
                    .lines
            };
            for l in lines {
                println!("{l}");
            }
            if cli.server {
                eprintln!("config: imported through the running server (it reloaded)");
            }
            Ok(())
        }
        _ => {
            print_help();
            Err(eyre!(usage))
        }
    }
}

/// Write `text` to `path` readable by its owner only: a bundle holds
/// secrets.
fn write_private(path: &str, text: &str) -> color_eyre::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| eyre!("write {path}: {e}"))?;
    f.write_all(text.as_bytes())?;
    Ok(())
}

fn reload_note(cli: &CliStore) -> &'static str {
    if cli.server {
        " (the running server reloaded it)"
    } else {
        ""
    }
}

/// Save `text` as document `name`: through the running server when
/// there is one, else validated and written to the store directly.
pub(crate) fn put(cli: &CliStore, name: &str, text: &str) -> color_eyre::Result<()> {
    if cli.server {
        for w in crate::client::config_put(name, text)? {
            eprintln!("warning: {w}");
        }
        return Ok(());
    }
    import_text(&cli.store, name, text)
}

/// `config list`: one line per document — name, last saved, size, and
/// the number of history entries.
pub(crate) fn list_lines(store: &ConfigStore) -> color_eyre::Result<Vec<String>> {
    let docs = store.docs().map_err(|e| eyre!(e))?;
    if docs.is_empty() {
        return Ok(vec!["no config documents yet (defaults apply)".into()]);
    }
    let mut out = vec![format!(
        "{:<20} {:<20} {:>8} {:>8}",
        "DOCUMENT", "LAST SAVED (UTC)", "BYTES", "HISTORY"
    )];
    for d in docs {
        let history = store.history(&d.name).map(|h| h.len()).unwrap_or(0);
        out.push(format!(
            "{:<20} {:<20} {:>8} {:>8}",
            d.name,
            d.saved_ms.map(format_utc).unwrap_or_else(|| "-".into()),
            d.bytes,
            history
        ));
    }
    Ok(out)
}

/// `config export`: the document's text, or its built-in default when it
/// has never been saved.
pub(crate) fn export_text(store: &ConfigStore, name: &str) -> color_eyre::Result<String> {
    if !is_valid_doc(name) {
        return Err(eyre!(
            "unknown config document `{name}` (expected config, keymaps, debug, rules or profile:<name>)"
        ));
    }
    match store.load(name).map_err(|e| eyre!(e))? {
        Some(t) => Ok(t),
        None if doc::FIXED.contains(&name) => Ok(config_hub::default_text(name).to_string()),
        None => Err(eyre!("no `{name}` document")),
    }
}

/// `config export --defaults [doc]` (the flag anywhere after `export`):
/// the document's built-in commented default - every key it accepts -
/// whatever is saved or overridden. `None`: no `--defaults` in `rest`.
/// An overlay has no defaults of its own (its keys are `config`'s).
pub(crate) fn defaults_text(rest: &[String]) -> Option<color_eyre::Result<&'static str>> {
    if !rest.iter().any(|a| a == "--defaults") {
        return None;
    }
    let names: Vec<&str> = rest
        .iter()
        .map(String::as_str)
        .filter(|a| *a != "--defaults")
        .collect();
    Some(match names.as_slice() {
        [] => Ok(config_hub::default_text(doc::CONFIG)),
        [name] if doc::FIXED.contains(name) => Ok(config_hub::default_text(name)),
        [name] if is_valid_doc(name) => Err(eyre!(
            "`{name}` is an overlay: it has no defaults of its own - its keys are config's (kludge config export --defaults)"
        )),
        [name] => Err(eyre!(
            "unknown config document `{name}` (expected config, keymaps, debug or rules)"
        )),
        _ => Err(eyre!("usage: kludge config export --defaults [doc]")),
    })
}

/// `config export` as the server loads the document (`config_hub`'s
/// order): with an override file set for it (`$KLUDGE_CONFIG_PATH` /
/// `$KLUDGE_DEBUG_CONFIG` / `$KLUDGE_RULES_PATH` in `ov`), that file's
/// text - a missing file is the built-in default, as the hub reads it -
/// and the stderr line saying so; else [`export_text`] and no line. An
/// unreadable override file is an error.
pub(crate) fn export_with(
    store: &ConfigStore,
    name: &str,
    ov: &Overrides,
) -> color_eyre::Result<(String, Option<String>)> {
    let Some((var, path)) = ov.for_doc(name) else {
        return Ok((export_text(store, name)?, None));
    };
    let from = format!("config: from {var} {}", path.display());
    match config_hub::read_override(path).map_err(|e| eyre!("{var}: {e}"))? {
        Some(text) => Ok((text, Some(from))),
        None => Ok((
            config_hub::default_text(name).to_string(),
            Some(format!("{from} (missing: the built-in default)")),
        )),
    }
}

/// `config import` without a server: validate with the document's real
/// deserializer, then save (history first).
pub(crate) fn import_text(store: &ConfigStore, name: &str, text: &str) -> color_eyre::Result<()> {
    config_hub::validate(name, text).map_err(|e| eyre!("`{name}` not saved: {e}"))?;
    store.save(name, text).map_err(|e| eyre!(e))
}

/// `bytes` into a new file at `path`, owner-only (`0600`): a document
/// can hold a header token or an API key. A file already there (another
/// user's, or a symlink planted in a shared temp dir) is removed first
/// and the write refuses to follow a link that reappears.
fn write_private_new(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let _ = std::fs::remove_file(path);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)?.write_all(bytes)
}

/// `config edit` with no server running: `$VISUAL` / `$EDITOR` on a temp
/// copy (`0600`), then import it. (With a server, the Settings tab opens
/// instead.)
fn edit(cli: &CliStore, name: &str) -> color_eyre::Result<()> {
    let before = export_text(&cli.store, name)?;
    let file = std::env::temp_dir().join(format!(
        "kludge-{}-{}.toml",
        name.replace(':', "-"),
        std::process::id()
    ));
    write_private_new(&file, before.as_bytes())?;
    let editor = std::env::var("VISUAL")
        .or_else(|_| std::env::var("EDITOR"))
        .unwrap_or_else(|_| "vi".into());
    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("{editor} \"$1\""))
        .arg("sh")
        .arg(&file)
        .status()
        .map_err(|e| eyre!("run {editor}: {e}"))?;
    if !status.success() {
        return Err(eyre!(
            "{editor} exited with {status}; {} left as is",
            file.display()
        ));
    }
    let after = std::fs::read_to_string(&file)?;
    if after == before {
        let _ = std::fs::remove_file(&file);
        eprintln!("config: `{name}` unchanged");
        return Ok(());
    }
    match put(cli, name, &after) {
        Ok(()) => {
            let _ = std::fs::remove_file(&file);
            eprintln!("config: saved `{name}`{}", reload_note(cli));
            Ok(())
        }
        // Keep the edit so it isn't lost to a typo.
        Err(e) => Err(eyre!(
            "{e}\nyour edit is kept at {} - fix it and `kludge config import {name} {}`",
            file.display(),
            file.display()
        )),
    }
}

/// `YYYY-MM-DD HH:MM:SS` for a unix-ms timestamp (UTC; no tz database).
pub(crate) fn format_utc(ms: u64) -> String {
    let secs = ms / 1000;
    let (days, rem) = (secs / 86_400, secs % 86_400);
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(mo <= 2);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{m:02}:{s:02}")
}

/// Each `config` verb's usage and what it does (the key search reads it,
/// as it reads the other areas' `VERBS`; `print_help` says the same).
pub(crate) const VERBS: &[(&str, &str)] = &[
    (
        "list",
        "kludge config list\n\
         The documents: last saved, size, history depth.",
    ),
    (
        "export",
        "kludge config export [doc]\n\
         kludge config export --defaults [doc]\n\
         Print a document (default: config) as TOML. --defaults prints its\n\
         built-in commented default instead - every key, its default and a\n\
         few words - whatever is saved.",
    ),
    (
        "import",
        "kludge config import <doc> <file|->\n\
         Validate a TOML file and save it as the document.",
    ),
    (
        "edit",
        "kludge config edit [doc]\n\
         Edit a document: the Settings tab with a server running, else $VISUAL / $EDITOR.",
    ),
    (
        "bundle export",
        "kludge config bundle export <file|-> [--http]\n\
         Save the whole setup - every document, overlay and profile (secrets\n\
         included), --http adds the HTTP collections - in one TOML file, to\n\
         move it to another machine.",
    ),
    (
        "bundle import",
        "kludge config bundle import <file|-> [--merge|--replace] [--only config|profiles|http]\n\
         Restore a bundle on this machine: merge (default) or replace;\n\
         a bad document imports nothing.",
    ),
];

fn print_help() {
    eprintln!(
        "kludge config - the config documents (stored in ~/.kludge/kludge.db)\n\
         \n\
         USAGE:\n  \
             kludge config list                  Documents, last saved, size, history depth.\n  \
             kludge config export [doc]          Print a document (default: config).\n  \
             kludge config export --defaults [doc]\n                                      Its built-in commented default: every\n                                      key with its default, whatever is saved.\n  \
             kludge config import <doc> <file>   Validate and save a file (`-` = stdin).\n  \
             kludge config edit [doc]            The Settings tab (server running), else\n                                      $VISUAL / $EDITOR; validate, save.\n  \
             kludge config bundle export <file|-> [--http]\n                                      Every document, overlay and profile\n                                      (secrets included!) in one TOML file;\n                                      --http adds the HTTP collections.\n  \
             kludge config bundle import <file|-> [--merge|--replace] [--only config|profiles|http]\n                                      Restore one: merge (default) replaces the\n                                      bundle's documents, merges profiles key by\n                                      key; replace also removes what it lacks.\n                                      A bad document imports nothing.\n\
         \n\
         Documents: config, keymaps, debug, rules, profile:<name>.\n\
         With a server running, import / edit save through it and it reloads.\n\
         $KLUDGE_CONFIG_PATH / $KLUDGE_DEBUG_CONFIG / $KLUDGE_RULES_PATH name\n\
         override files that win over the store (tests, isolated daemons)."
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `config edit`'s temp copy is owner-only and replaces whatever was
    /// at its name (a planted symlink is never followed).
    #[cfg(unix)]
    #[test]
    fn the_edit_copy_is_private_and_never_follows_a_link() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("kludge-cfg-edit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let target = d.join("elsewhere");
        std::fs::write(&target, "untouched").unwrap();
        let file = d.join("kludge-config-1.toml");
        std::os::unix::fs::symlink(&target, &file).unwrap();
        write_private_new(&file, b"api_key = \"x\"\n").unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "untouched");
        let meta = std::fs::symlink_metadata(&file).unwrap();
        assert!(meta.is_file());
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&d);
    }

    fn store(tag: &str) -> (ConfigStore, std::path::PathBuf) {
        let (kv, dir) = crate::config_hub::tests::temp_store(tag);
        (ConfigStore::new(kv), dir)
    }

    /// `export --defaults [doc]`: the built-in commented default, whatever
    /// is saved; the flag anywhere; an overlay, an unknown document or two
    /// names refused; no `--defaults` is the plain export.
    #[test]
    fn export_defaults_prints_the_built_in_text_whatever_is_saved() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let (s, dir) = store("cli-export-defaults");
        let mine = "# mine\n[editor]\ntab_width = 4\n";
        import_text(&s, "config", mine).unwrap();
        assert_eq!(
            export_text(&s, "config").unwrap(),
            mine,
            "export is the saved text"
        );
        for a in [
            &["--defaults"][..],
            &["--defaults", "config"],
            &["config", "--defaults"],
        ] {
            assert_eq!(
                defaults_text(&args(a)).unwrap().unwrap(),
                kludge_config::DEFAULT_TOML,
                "{a:?}"
            );
        }
        for doc in ["keymaps", "debug", "rules"] {
            assert_eq!(
                defaults_text(&args(&["--defaults", doc])).unwrap().unwrap(),
                config_hub::default_text(doc)
            );
        }
        let err = |a: &[&str]| defaults_text(&args(a)).unwrap().unwrap_err().to_string();
        assert!(err(&["--defaults", "profile:work"]).contains("is an overlay"));
        assert!(err(&["--defaults", "bogus"]).contains("unknown config document `bogus`"));
        assert!(err(&["--defaults", "config", "keymaps"]).starts_with("usage:"));
        assert!(defaults_text(&args(&["config"])).is_none());
        assert!(defaults_text(&[]).is_none());
        let usage = VERBS.iter().find(|(v, _)| *v == "export").unwrap().1;
        assert!(
            usage.contains("kludge config export --defaults [doc]"),
            "{usage}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Plan test 7 (config half): export / import round-trip a document,
    /// byte for byte, and a bad document is refused unsaved.
    #[test]
    fn export_import_round_trip() {
        let (s, dir) = store("cli-roundtrip");
        // Never saved: export gives the built-in default.
        assert_eq!(
            export_text(&s, "keymaps").unwrap(),
            config_hub::default_text("keymaps")
        );
        assert!(export_text(&s, "profile:none").is_err());
        assert!(export_text(&s, "bogus").is_err());

        let text = "# my keys\n[global]\n\"F2\" = \"chat.focus\"   # focus\n";
        import_text(&s, "keymaps", text).unwrap();
        assert_eq!(export_text(&s, "keymaps").unwrap(), text);
        let file = dir.join("exported.toml");
        std::fs::write(&file, export_text(&s, "keymaps").unwrap()).unwrap();
        import_text(&s, "keymaps", &std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(
            export_text(&s, "keymaps").unwrap(),
            text,
            "file round trip is lossless"
        );

        let bad = "[editor]\ntab_width = \"x\"\n";
        assert!(import_text(&s, "config", bad).is_err());
        assert_eq!(s.load("config").unwrap(), None, "nothing saved");

        import_text(&s, "profile:work", "[editor]\ntab_width = 4\n").unwrap();
        let lines = list_lines(&s).unwrap();
        assert!(lines[0].starts_with("DOCUMENT"));
        assert!(lines.iter().any(|l| l.starts_with("keymaps")));
        assert!(lines.iter().any(|l| l.starts_with("profile:work")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `config export` honours the override files as the hub does: the
    /// file's text over the store's row, with the `config: from $VAR
    /// <path>` line; a missing file is the default; a document with no
    /// override (or none set) is the store's, no line. The override is
    /// handed in (`Overrides`), never set in this process's environment.
    #[test]
    fn export_honours_the_override_files() {
        let (s, dir) = store("cli-export-override");
        import_text(&s, "config", "[editor]\ntab_width = 2\n").unwrap();
        import_text(&s, "rules", "# stored rules\n").unwrap();
        let file = dir.join("override.toml");
        std::fs::write(&file, "# from the override\n[editor]\ntab_width = 8\n").unwrap();
        let debug_file = dir.join("debug.toml");
        std::fs::write(&debug_file, "# debug override\n").unwrap();
        let ov = Overrides {
            config: Some(file.clone()),
            debug: Some(debug_file.clone()),
            rules: Some(dir.join("missing-rules.toml")),
        };

        let (text, note) = export_with(&s, "config", &ov).unwrap();
        assert_eq!(text, "# from the override\n[editor]\ntab_width = 8\n");
        assert_eq!(
            note.as_deref(),
            Some(&format!("config: from $KLUDGE_CONFIG_PATH {}", file.display())[..])
        );
        // The hub reads the same text.
        let snap = config_hub::load_snapshot(&s, &ov);
        assert_eq!(snap.config.editor.tab_width, 8);

        let (text, note) = export_with(&s, "debug", &ov).unwrap();
        assert_eq!(text, "# debug override\n");
        assert_eq!(
            note.as_deref(),
            Some(&format!("config: from $KLUDGE_DEBUG_CONFIG {}", debug_file.display())[..])
        );
        let (text, note) = export_with(&s, "rules", &ov).unwrap();
        assert_eq!(
            text,
            config_hub::default_text("rules"),
            "missing: the default, not the row"
        );
        assert!(
            note.as_deref()
                .unwrap()
                .starts_with("config: from $KLUDGE_RULES_PATH ")
                && note
                    .as_deref()
                    .unwrap()
                    .ends_with(" (missing: the built-in default)"),
            "{note:?}"
        );
        // No override for keymaps; none set: the store's text, no line.
        let (text, note) = export_with(&s, "keymaps", &ov).unwrap();
        assert_eq!(text, config_hub::default_text("keymaps"));
        assert_eq!(note, None);
        let (text, note) = export_with(&s, "config", &Overrides::default()).unwrap();
        assert_eq!(text, "[editor]\ntab_width = 2\n");
        assert_eq!(note, None);
        // An unreadable override is an error, not a silent default.
        let ov = Overrides {
            config: Some(dir.clone()),
            ..Overrides::default()
        };
        assert!(export_with(&s, "config", &ov).is_err());
        assert!(export_with(&s, "bogus", &ov).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn utc_formatting() {
        assert_eq!(format_utc(0), "1970-01-01 00:00:00");
        assert_eq!(format_utc(1_758_000_000_000), "2025-09-16 05:20:00");
        assert_eq!(format_utc(951_782_400_000), "2000-02-29 00:00:00");
    }
}
