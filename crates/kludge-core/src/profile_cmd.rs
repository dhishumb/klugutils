//! `kludge profile list | import | export` - the profiles from the
//! command line (`kludge env ...` is the old name: still accepted, with
//! a note, for one release).
//!
//! Reads go straight to the database (SQLite in WAL mode: readers never
//! block). An import
//! goes through the running server when there is one
//! (`ClientMsg::EnvPut`), so every session's HTTP / Settings tab and child
//! environment re-read the profile; without a server it writes the store
//! directly (after the server's first-start work: seeding, the HTTP-env
//! migration and its cleanup).

use std::io::{Read, Write};
use std::sync::Arc;

use color_eyre::eyre::eyre;
use kludge_storage::{
    EnvProfile, EnvStore, KvStore, MergeCounts, Section, is_valid_profile_name, parse_sections,
    to_dotenv, to_sectioned_dotenv,
};

/// Merge `.env` text into `profile` (created when missing): lines go to
/// part `section`, unless the text has `# [http]` / `# [env]` markers,
/// which split it. Every line must parse (bad lines are reported by
/// number and nothing is saved); existing keys are overwritten, new
/// secret-looking keys flagged. Shared by the CLI and the server's
/// `EnvPut`.
pub(crate) fn import_text(
    store: &EnvStore,
    profile: &str,
    section: Section,
    text: &str,
) -> color_eyre::Result<MergeCounts> {
    if !is_valid_profile_name(profile) {
        return Err(eyre!(
            "bad profile name `{profile}` (letters, digits, - _ . only)"
        ));
    }
    let parsed = parse_sections(text, section);
    if !parsed.errors.is_empty() {
        return Err(eyre!(
            "profile `{profile}` not saved: {}",
            parsed.error_summary()
        ));
    }
    let mut p = store
        .load(profile)
        .map_err(|e| eyre!(e))?
        .unwrap_or_else(|| EnvProfile::new_seeded(profile));
    let mut c = MergeCounts::default();
    for s in Section::ALL {
        let m = p.merge_pairs(s, parsed.pairs(s));
        c.added += m.added;
        c.replaced += m.replaced;
        c.unchanged += m.unchanged;
    }
    store.save(&p).map_err(|e| eyre!(e))?;
    Ok(c)
}

/// What `export` writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExportPart {
    One(Section),
    /// Both, under `# [http]` / `# [env]` markers.
    All,
}

/// `profile export`: one part (or both) as `.env` text (real values).
pub(crate) fn export_text(
    store: &EnvStore,
    profile: &str,
    part: ExportPart,
) -> color_eyre::Result<String> {
    match store.load(profile).map_err(|e| eyre!(e))? {
        Some(p) => Ok(match part {
            ExportPart::One(s) => to_dotenv(p.vars(s)),
            ExportPart::All => to_sectioned_dotenv(&p.http, &p.env),
        }),
        None => Err(eyre!("no profile `{profile}`")),
    }
}

/// `profile list`: one line per profile - name, http / env vars,
/// secrets, last saved.
pub(crate) fn list_lines(store: &EnvStore, starting: &str) -> color_eyre::Result<Vec<String>> {
    let all = store.load_all().map_err(|e| eyre!(e))?;
    if all.is_empty() {
        return Ok(vec!["no profiles yet".into()]);
    }
    let mut out = vec![format!(
        "{:<20} {:>5} {:>5} {:>8}  {}",
        "PROFILE", "HTTP", "ENV", "SECRETS", "LAST SAVED (UTC)"
    )];
    for p in all {
        let saved = store
            .saved_ms(&p.name)
            .ok()
            .flatten()
            .map(crate::config_cmd::format_utc)
            .unwrap_or_else(|| "-".into());
        let mark = if p.name == starting {
            "  ([profiles] active)"
        } else {
            ""
        };
        out.push(format!(
            "{:<20} {:>5} {:>5} {:>8}  {saved}{mark}",
            p.name,
            p.http.len(),
            p.env.len(),
            p.http
                .iter()
                .chain(p.env.iter())
                .filter(|v| v.secret)
                .count()
        ));
    }
    Ok(out)
}

/// Split `--http` / `--env` / `--all` off `args`.
fn flags(args: &[String]) -> (Vec<&String>, Vec<&str>) {
    let (f, rest): (Vec<&String>, Vec<&String>) = args.iter().partition(|a| a.starts_with("--"));
    (rest, f.into_iter().map(String::as_str).collect())
}

/// Run `kludge profile <args>`; `alias` is the word typed (`env` is the
/// deprecated one).
pub fn run(args: &[String], alias: &str) -> color_eyre::Result<()> {
    if alias == "env" {
        eprintln!(
            "kludge: `kludge env` is now `kludge profile` (the old name goes in a later release)"
        );
    }
    let sub = args.first().map(String::as_str);
    if matches!(sub, None | Some("--help") | Some("-h") | Some("help")) {
        print_help();
        return Ok(());
    }
    let (pos, fl) = flags(&args[1..]);
    let section = |default: Section| -> color_eyre::Result<Section> {
        match fl.as_slice() {
            [] => Ok(default),
            ["--http"] => Ok(Section::Http),
            ["--env"] => Ok(Section::Env),
            other => Err(eyre!(
                "profile: unexpected flags {other:?} (--http or --env)"
            )),
        }
    };
    let cli = crate::config_cmd::open_store()?;
    let kv: Arc<dyn KvStore> = cli.kv.clone();
    let store = EnvStore::new(kv);
    if !cli.server {
        for line in store.prepare() {
            eprintln!("kludge: {line}");
        }
    }
    match (sub, pos.as_slice()) {
        (Some("list"), []) if fl.is_empty() => {
            let starting = crate::config_hub::load_snapshot(
                &cli.store,
                &crate::config_hub::Overrides::from_env(),
            )
            .config
            .profiles
            .starting_profile()
            .to_string();
            for line in list_lines(&store, &starting)? {
                println!("{line}");
            }
            Ok(())
        }
        (Some("export"), [profile]) => {
            let part = match fl.as_slice() {
                ["--all"] => ExportPart::All,
                _ => ExportPart::One(section(Section::Env)?),
            };
            let mut out = std::io::stdout().lock();
            out.write_all(export_text(&store, profile, part)?.as_bytes())?;
            out.flush()?;
            Ok(())
        }
        (Some("import"), [profile, file]) => {
            let section = section(Section::Env)?;
            let text = if file.as_str() == "-" {
                let mut t = String::new();
                std::io::stdin().read_to_string(&mut t)?;
                t
            } else {
                std::fs::read_to_string(file).map_err(|e| eyre!("read {file}: {e}"))?
            };
            let (added, replaced, note) = if cli.server {
                let (a, r, _) = crate::client::env_put(profile, section, &text)?;
                (a, r, " (through the running server)")
            } else {
                let c = import_text(&store, profile, section, &text)?;
                (c.added, c.replaced, "")
            };
            eprintln!("profile `{profile}`: added {added}, replaced {replaced}{note}");
            Ok(())
        }
        _ => {
            print_help();
            Err(eyre!(
                "profile: unknown or malformed subcommand - see above"
            ))
        }
    }
}

fn print_help() {
    eprintln!(
        "kludge profile - profiles (KEY=value sets, stored in ~/.kludge/kludge.db)\n\
         \n\
         A profile has two parts: http (the HTTP tab's {{{{KEY}}}}) and env (the\n\
         environment of what a session spawns: the inline terminal, chat !sh,\n\
         debug launches, git, the coder loop's test command).\n\
         \n\
         USAGE:\n  \
             kludge profile list                          Profiles: http / env var counts,\n                                                  secrets, last saved.\n  \
             kludge profile export <name> [--http|--env|--all]\n                                                  Print a part as .env text (real\n                                                  values; default --env; --all marks\n                                                  both with # [http] / # [env]).\n  \
             kludge profile import <name> <file> [--http|--env]\n                                                  Merge a .env file (`-` = stdin) into\n                                                  a part (default --env; # [http] /\n                                                  # [env] markers in the file win);\n                                                  existing keys are overwritten, bad\n                                                  lines refused.\n\
         \n\
         Each session's active profile is its own (profile:<name> in the tab bar;\n\
         `s` in the Settings tab, Enter in the HTTP sidebar's Profiles view);\n\
         [profiles] active is where a session starts. With a server running,\n\
         import saves through it and every session re-reads."
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(tag: &str) -> (EnvStore, std::path::PathBuf) {
        let (kv, dir) = crate::config_hub::tests::temp_store(tag);
        let s = EnvStore::new(kv);
        s.prepare();
        (s, dir)
    }

    /// `profile import` / `export` round-trip a profile through a file
    /// (both parts with `--all`); import defaults to `env`; a bad line is
    /// refused with its number and nothing is saved.
    #[test]
    fn import_export_round_trip() {
        let (s, dir) = store("profile-cli");
        let text = "# exported\nDB_URL=postgres://u@h/db\nexport API_TOKEN=\"t o k\"\nEMPTY=\n";
        let c = import_text(&s, "dev", Section::Env, text).unwrap();
        assert_eq!((c.added, c.replaced), (3, 0));
        let dev = s.load("dev").unwrap().unwrap();
        let own = |p: &kludge_storage::EnvProfile| {
            p.env
                .iter()
                .filter(|v| !kludge_storage::CLOUD_SEED_KEYS.contains(&v.key.as_str()))
                .count()
        };
        assert_eq!(
            (dev.http.len(), own(&dev)),
            (0, 3),
            "env by default (next to the seeded cloud keys)"
        );
        import_text(&s, "dev", Section::Http, "BASE_URL=http://x\n").unwrap();

        let all = export_text(&s, "dev", ExportPart::All).unwrap();
        assert!(
            all.starts_with("# [http]\nBASE_URL=http://x\n# [env]\n"),
            "{all}"
        );
        assert_eq!(
            export_text(&s, "dev", ExportPart::One(Section::Http)).unwrap(),
            "BASE_URL=http://x\n"
        );
        let file = dir.join("dev.env");
        std::fs::write(&file, &all).unwrap();
        let c = import_text(
            &s,
            "qa",
            Section::Env,
            &std::fs::read_to_string(&file).unwrap(),
        )
        .unwrap();
        assert_eq!(c.added, 4);
        let (qa, dev) = (
            s.load("qa").unwrap().unwrap(),
            s.load("dev").unwrap().unwrap(),
        );
        assert!(
            qa.same_vars(&dev),
            "file round trip is lossless, parts and secret flags included"
        );
        assert!(dev.get(Section::Env, "API_TOKEN").unwrap().secret);

        let before = s.load("dev").unwrap().unwrap();
        let err = import_text(&s, "dev", Section::Env, "A=1\nB=2\nNOEQUALS\n").unwrap_err();
        assert!(err.to_string().contains("line 3"), "{err}");
        assert_eq!(s.load("dev").unwrap().unwrap(), before, "nothing saved");
        assert!(import_text(&s, "../x", Section::Env, "A=1\n").is_err());
        assert!(export_text(&s, "nope", ExportPart::All).is_err());

        // Names are case-insensitive: `QA` is `qa` for import and export.
        import_text(&s, "QA", Section::Http, "EXTRA=1\n").unwrap();
        assert!(
            s.list().unwrap().iter().all(|n| n != "QA"),
            "no second profile"
        );
        assert_eq!(
            export_text(&s, "QA", ExportPart::One(Section::Http)).unwrap(),
            export_text(&s, "qa", ExportPart::One(Section::Http)).unwrap()
        );
        assert!(
            export_text(&s, "QA", ExportPart::One(Section::Http))
                .unwrap()
                .contains("EXTRA=1")
        );

        // A new profile is created by import.
        import_text(&s, "staging", Section::Env, "HOST=s\n").unwrap();
        let lines = list_lines(&s, "local").unwrap();
        assert!(lines[0].starts_with("PROFILE"));
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("local") && l.contains("([profiles] active)"))
        );
        assert!(lines.iter().any(|l| l.starts_with("staging")));
        let dev = lines.iter().find(|l| l.starts_with("dev ")).unwrap();
        // 1 http, 3 + the 9 seeded cloud keys env, 2 secrets (API_TOKEN and
        // the empty CLOUD_PASSWORD).
        assert!(dev.contains("    1    12        2"), "{dev}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
