//! `kludge env list | import | export` - the environment profiles from
//! the command line.
//!
//! Reads go straight to LanceDB (concurrent readers are fine). An import
//! goes through the running server when there is one
//! (`ClientMsg::EnvPut`), so every session's HTTP tab re-reads the
//! profile; without a server it writes the store directly (after the
//! server's first-start work: seeding and the HTTP-env migration).

use std::io::{Read, Write};
use std::sync::Arc;

use color_eyre::eyre::eyre;
use kludge_storage::{
    EnvProfile, EnvStore, KvStore, MergeCounts, is_valid_profile_name, parse_dotenv, to_dotenv,
};

/// Merge `.env` text into `profile` (created when missing): every line
/// must parse (bad lines are reported by number and nothing is saved);
/// existing keys are overwritten, new secret-looking keys flagged.
/// Shared by the CLI and the server's `EnvPut`.
pub(crate) fn import_text(
    store: &EnvStore,
    profile: &str,
    text: &str,
) -> color_eyre::Result<MergeCounts> {
    if !is_valid_profile_name(profile) {
        return Err(eyre!(
            "bad profile name `{profile}` (letters, digits, - _ . only)"
        ));
    }
    let parsed = parse_dotenv(text);
    if !parsed.errors.is_empty() {
        return Err(eyre!(
            "env `{profile}` not saved: {}",
            parsed.error_summary()
        ));
    }
    let mut p = store
        .load(profile)
        .map_err(|e| eyre!(e))?
        .unwrap_or_else(|| EnvProfile::new(profile));
    let c = p.merge_pairs(&parsed.pairs);
    store.save(&p).map_err(|e| eyre!(e))?;
    Ok(c)
}

/// `env export`: the profile as `.env` text (real values).
pub(crate) fn export_text(store: &EnvStore, profile: &str) -> color_eyre::Result<String> {
    match store.load(profile).map_err(|e| eyre!(e))? {
        Some(p) => Ok(to_dotenv(&p.vars)),
        None => Err(eyre!("no environment profile `{profile}`")),
    }
}

/// `env list`: one line per profile - name, vars, secrets, last saved.
pub(crate) fn list_lines(store: &EnvStore, starting: &str) -> color_eyre::Result<Vec<String>> {
    let all = store.load_all().map_err(|e| eyre!(e))?;
    if all.is_empty() {
        return Ok(vec!["no environment profiles yet".into()]);
    }
    let mut out = vec![format!(
        "{:<20} {:>6} {:>8}  {}",
        "PROFILE", "VARS", "SECRETS", "LAST SAVED (UTC)"
    )];
    for p in all {
        let saved = store
            .saved_ms(&p.name)
            .ok()
            .flatten()
            .map(crate::config_cmd::format_utc)
            .unwrap_or_else(|| "-".into());
        let mark = if p.name == starting {
            "  ([env] active)"
        } else {
            ""
        };
        out.push(format!(
            "{:<20} {:>6} {:>8}  {saved}{mark}",
            p.name,
            p.vars.len(),
            p.vars.iter().filter(|v| v.secret).count()
        ));
    }
    Ok(out)
}

pub fn run(rt: tokio::runtime::Handle, args: &[String]) -> color_eyre::Result<()> {
    let sub = args.first().map(String::as_str);
    if matches!(sub, None | Some("--help") | Some("-h") | Some("help")) {
        print_help();
        return Ok(());
    }
    let cli = crate::config_cmd::open_store(rt)?;
    let kv: Arc<dyn KvStore> = cli.kv.clone();
    let store = EnvStore::new(kv);
    if !cli.server {
        for line in store.prepare() {
            eprintln!("kludge: {line}");
        }
    }
    match (sub, &args[1..]) {
        (Some("list"), []) => {
            let starting = crate::config_hub::load_snapshot(
                &cli.store,
                &crate::config_hub::Overrides::from_env(),
            )
            .config
            .env
            .starting_profile()
            .to_string();
            for line in list_lines(&store, &starting)? {
                println!("{line}");
            }
            Ok(())
        }
        (Some("export"), [profile]) => {
            let mut out = std::io::stdout().lock();
            out.write_all(export_text(&store, profile)?.as_bytes())?;
            out.flush()?;
            Ok(())
        }
        (Some("import"), [profile, file]) => {
            let text = if file == "-" {
                let mut t = String::new();
                std::io::stdin().read_to_string(&mut t)?;
                t
            } else {
                std::fs::read_to_string(file).map_err(|e| eyre!("read {file}: {e}"))?
            };
            let (added, replaced, note) = if cli.server {
                let (a, r, _) = crate::client::env_put(profile, &text)?;
                (a, r, " (through the running server)")
            } else {
                let c = import_text(&store, profile, &text)?;
                (c.added, c.replaced, "")
            };
            eprintln!("env: `{profile}`: added {added}, replaced {replaced}{note}");
            Ok(())
        }
        _ => {
            print_help();
            Err(eyre!("env: unknown or malformed subcommand - see above"))
        }
    }
}

fn print_help() {
    eprintln!(
        "kludge env - environment profiles (KEY=value sets, stored in LanceDB)\n\
         \n\
         USAGE:\n  \
             kludge env list                       Profiles, var and secret counts, last saved.\n  \
             kludge env export <profile>           Print the profile as .env text (real values).\n  \
             kludge env import <profile> <file>    Merge a .env file (`-` = stdin) into the profile;\n                                        existing keys are overwritten, bad lines refused.\n\
         \n\
         Each session's active profile is its own (env:<name> in the tab bar; `s` in\n\
         the Settings tab, `E` in the HTTP tab); [env] active is where a session starts.\n\
         With a server running, import saves through it and every session re-reads."
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(tag: &str) -> (EnvStore, std::path::PathBuf) {
        let (kv, dir) = crate::config_hub::tests::temp_lance(tag);
        let s = EnvStore::new(kv);
        s.prepare();
        (s, dir)
    }

    /// `env import` / `export` round-trip a profile through a file; a bad
    /// line is refused with its number and nothing is saved.
    #[test]
    fn import_export_round_trip() {
        let (s, dir) = store("env-cli");
        let text = "# exported\nDB_URL=postgres://u@h/db\nexport API_TOKEN=\"t o k\"\nEMPTY=\n";
        let c = import_text(&s, "dev", text).unwrap();
        assert_eq!((c.added, c.replaced), (3, 0));
        let out = export_text(&s, "dev").unwrap();
        let file = dir.join("dev.env");
        std::fs::write(&file, &out).unwrap();
        let c = import_text(&s, "qa", &std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(c.added, 3);
        assert_eq!(
            s.load("qa").unwrap().unwrap().vars,
            s.load("dev").unwrap().unwrap().vars,
            "file round trip is lossless, secret flags included"
        );
        assert!(
            s.load("dev")
                .unwrap()
                .unwrap()
                .get("API_TOKEN")
                .unwrap()
                .secret
        );

        let before = s.load("dev").unwrap().unwrap();
        let err = import_text(&s, "dev", "A=1\nB=2\nNOEQUALS\n").unwrap_err();
        assert!(err.to_string().contains("line 3"), "{err}");
        assert_eq!(s.load("dev").unwrap().unwrap(), before, "nothing saved");
        assert!(import_text(&s, "../x", "A=1\n").is_err());
        assert!(export_text(&s, "nope").is_err());

        // A new profile is created by import.
        import_text(&s, "staging", "HOST=s\n").unwrap();
        let lines = list_lines(&s, "local").unwrap();
        assert!(lines[0].starts_with("PROFILE"));
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("local") && l.contains("([env] active)"))
        );
        assert!(lines.iter().any(|l| l.starts_with("staging")));
        let dev = lines.iter().find(|l| l.starts_with("dev ")).unwrap();
        assert!(dev.contains("     3        1"), "{dev}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
