//! `kludge cloud check [profile]` - resolve a profile's cloud
//! credentials and run one read-only probe per configured service
//! (`kludge_tab_cloud::check`). Opens LanceDB directly (no server
//! needed): stored temporary credentials (`cloud/creds`) are used while
//! valid, else the login runs and its set is stored - the only write.
//!
//! `kludge cloud logout [profile] | --all` removes stored credentials
//! (and compacts the table, so they leave the old Lance versions too);
//! through the server when one is up, so its sessions drop their copies.

use std::io::Write;
use std::sync::Arc;
use std::time::SystemTime;

use color_eyre::eyre::eyre;
use kludge_ipc::DbOp;
use kludge_storage::{ConfigStore, EnvStore, KvStore, LanceStore};
use kludge_tab_cloud::Backends;
use kludge_tab_cloud::auth::{CloudEnv, CredCache, CredStore};
use kludge_tab_cloud::check;

/// The check's report text and exit code for `profile` (default: the
/// `[profiles] active` one) in `kv`, probing through `backends`.
pub(crate) fn check_text(
    kv: Arc<dyn KvStore>,
    profile: Option<&str>,
    backends: &Backends,
    rt: &tokio::runtime::Handle,
) -> color_eyre::Result<(String, i32)> {
    let name = profile_name(&kv, profile);
    let p = EnvStore::new(kv.clone())
        .load(&name)
        .map_err(|e| eyre!(e))?
        .ok_or_else(|| eyre!("no profile `{name}` (see `kludge profile list`)"))?;
    let env = CloudEnv::from_profile(&p);
    let cache = CredCache::new().with_store(CredStore::new(kv));
    let report = rt.block_on(check::run(&env, backends, &cache, SystemTime::now()));
    Ok((report.render(), report.exit_code()))
}

/// `profile`, else the `[profiles] active` one.
fn profile_name(kv: &Arc<dyn KvStore>, profile: Option<&str>) -> String {
    match profile {
        Some(p) => p.to_string(),
        None => crate::config_hub::load_snapshot(
            &ConfigStore::new(kv.clone()),
            &crate::config_hub::Overrides::from_env(),
        )
        .config
        .profiles
        .starting_profile()
        .to_string(),
    }
}

/// `kludge cloud logout`'s target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Logout {
    /// One profile (`None`: the `[profiles] active` one).
    Profile(Option<String>),
    All,
}

/// Remove the stored credentials `who` names: the row(s) through `run`
/// (the server's `DbOp` handler, or `db_cmd::perform` with no server),
/// then a compaction of `cloud/creds`. Returns the lines to print.
pub(crate) fn logout_text(
    kv: &Arc<dyn KvStore>,
    who: &Logout,
    run: impl Fn(DbOp) -> color_eyre::Result<Vec<String>>,
) -> color_eyre::Result<String> {
    let table = kludge_tab_cloud::auth::store::TABLE.to_string();
    let stored = CredStore::new(kv.clone()).list().map_err(|e| eyre!(e))?;
    let (n, what, key, prefix) = match who {
        Logout::All => (
            stored.len(),
            "every profile".to_string(),
            String::new(),
            true,
        ),
        Logout::Profile(p) => {
            let name = profile_name(kv, p.as_deref());
            let n = stored.iter().filter(|s| s.profile == name).count();
            (n, format!("profile `{name}`"), name, false)
        }
    };
    if n == 0 {
        return Ok(format!("no stored cloud credentials for {what}\n"));
    }
    run(DbOp::Delete {
        table: table.clone(),
        key,
        prefix,
    })?;
    run(DbOp::Compact { table: Some(table) })?;
    Ok(format!(
        "removed {n} stored cloud credential set(s) for {what}\n"
    ))
}

/// Run `kludge cloud <args>`.
pub fn run(rt: tokio::runtime::Handle, args: &[String]) -> color_eyre::Result<()> {
    match (args.first().map(String::as_str), &args[args.len().min(1)..]) {
        (None | Some("--help" | "-h" | "help"), _) => {
            print_help();
            Ok(())
        }
        (Some("check"), rest) if rest.len() <= 1 && !rest.iter().any(|a| a.starts_with('-')) => {
            let lance =
                LanceStore::open_default(rt.clone()).map_err(|e| eyre!("lance open: {e}"))?;
            let (text, code) = check_text(
                Arc::new(lance),
                rest.first().map(String::as_str),
                &Backends::real(),
                &rt,
            )?;
            let mut out = std::io::stdout().lock();
            out.write_all(text.as_bytes())?;
            out.flush()?;
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        (Some("logout"), rest) if rest.len() <= 1 => {
            let who = match rest.first().map(String::as_str) {
                Some("--all") => Logout::All,
                Some(p) if p.starts_with('-') => {
                    print_help();
                    return Err(eyre!("cloud logout: unknown flag `{p}`"));
                }
                p => Logout::Profile(p.map(str::to_string)),
            };
            let lance =
                LanceStore::open_default(rt.clone()).map_err(|e| eyre!("lance open: {e}"))?;
            let kv: Arc<dyn KvStore> = Arc::new(lance);
            let text = if crate::server::server_running() {
                // The server's sessions hold copies in memory: its write
                // tells them (`cloud_creds_generation`).
                logout_text(&kv, &who, crate::client::db_op)?
            } else {
                let direct = kv.clone();
                logout_text(&kv, &who, move |op| {
                    crate::db_cmd::perform(&*direct, &op).map_err(|e| eyre!("cloud logout: {e}"))
                })?
            };
            print!("{text}");
            Ok(())
        }
        _ => {
            print_help();
            Err(eyre!("cloud: unknown or malformed subcommand - see above"))
        }
    }
}

fn print_help() {
    eprintln!(
        "kludge cloud - the Cloud tab's services from the command line\n\
         \n\
         USAGE:\n  \
             kludge cloud check [profile]\n      \
                 Resolve the profile's credentials (default: the [profiles] active\n      \
                 profile), then probe each configured service read-only: S3\n      \
                 ListBuckets, DynamoDB ListTables, Valkey PING + INFO server. Prints\n      \
                 ok / fail: <error> / skip per service with timings; exits 1 when a\n      \
                 configured service fails or nothing is configured. No server needed.\n      \
                 Stored temporary credentials are used while valid (`stored, 54m\n      \
                 left`); else the login runs and its set is stored.\n  \
             kludge cloud logout [profile] | --all\n      \
                 Remove the stored temporary credentials of the profile (default: the\n      \
                 active one) or of every profile; the next use logs in again.\n\
         \n\
         Credentials come from the profile: AWS_REGION plus either static keys\n\
         (AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY, AWS_SESSION_TOKEN) or a login\n\
         command, CLOUD_LOGIN_CMD, that prints AWS credential-process JSON. Its\n\
         {{user}} {{password}} {{region}} {{role}} {{account}} come from CLOUD_USER,\n\
         CLOUD_PASSWORD, AWS_REGION, CLOUD_ROLE, CLOUD_ACCOUNT. Values are never\n\
         printed. See docs/guides/cloud.md."
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use kludge_storage::{EnvProfile, Section};
    use kludge_tab_cloud::mock::{Down, Mocks};

    fn save(kv: &Arc<dyn KvStore>, name: &str, vars: &[(&str, &str)]) {
        let mut p = EnvProfile::new(name);
        let pairs: Vec<(String, String)> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        p.merge_pairs(Section::Env, &pairs);
        EnvStore::new(kv.clone()).save(&p).unwrap();
    }

    /// `kludge cloud check` over an isolated store and mocks: the named
    /// profile, the `[profiles] active` default, a failing service's
    /// exit code, an unknown profile; no value printed, no network.
    #[test]
    fn check_reports_and_exit_codes() {
        let (kv, dir) = crate::config_hub::tests::temp_lance("cloud-check");
        let rt = crate::app::test_support::runtime();
        let full = [
            ("AWS_REGION", "us-east-1"),
            ("AWS_ACCESS_KEY_ID", "AKIACHECK"),
            ("AWS_SECRET_ACCESS_KEY", "check-secret-never-printed"),
            ("VALKEY_URL", "redis://mock.invalid:6379"),
        ];
        save(&kv, "dev", &full);
        save(&kv, kludge_config::DEFAULT_PROFILE, &full[..3]);
        let mocks = Mocks::sample();

        let (text, code) = check_text(kv.clone(), Some("dev"), &mocks.backends(), &rt).unwrap();
        assert_eq!(code, 0, "{text}");
        assert!(
            text.starts_with("kludge cloud check - profile `dev`\n"),
            "{text}"
        );
        for want in [
            "credentials  ok    static (no expiry)",
            "s3           ok    ListBuckets: 2 buckets",
            "dynamodb     ok    ListTables: 2 tables",
            "valkey       ok    PING: PONG, valkey 8.0.0",
            "result: ok",
        ] {
            assert!(text.contains(want), "{want}:\n{text}");
        }
        assert!(
            !text.contains("check-secret") && !text.contains("AKIACHECK"),
            "{text}"
        );

        // No profile named: the `[profiles] active` one (the default).
        let (text, code) = check_text(kv.clone(), None, &mocks.backends(), &rt).unwrap();
        assert!(text.contains("profile `local`"), "{text}");
        assert!(text.contains("valkey       skip: not configured"), "{text}");
        assert_eq!(code, 0, "{text}");

        // A configured service that fails: exit 1.
        let mut b = mocks.backends();
        b.ddb = Arc::new(Down::new("dynamodb: UnrecognizedClientException"));
        let (text, code) = check_text(kv.clone(), Some("dev"), &b, &rt).unwrap();
        assert_eq!(code, 1, "{text}");
        assert!(
            text.contains("dynamodb     fail: dynamodb: UnrecognizedClientException"),
            "{text}"
        );

        let err = check_text(kv, Some("nope"), &mocks.backends(), &rt).unwrap_err();
        assert!(err.to_string().contains("no profile `nope`"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `kludge cloud check` over a login command: the first run logs in
    /// and stores the set, the next says `stored, 54m left` without
    /// running the command; `logout` removes the row (then the check logs
    /// in again), `--all` every row; startup's prune drops expired rows.
    #[test]
    fn check_uses_stored_credentials_and_logout_removes_them() {
        let (kv, dir) = crate::config_hub::tests::temp_lance("cloud-stored");
        let rt = crate::app::test_support::runtime();
        let (script, n) = kludge_tab_cloud::mock::login_script(&dir.join("login"), "0", 0);
        let cmd = script.display().to_string();
        save(
            &kv,
            "dev",
            &[("AWS_REGION", "us-east-1"), ("CLOUD_LOGIN_CMD", &cmd)],
        );
        save(
            &kv,
            "qa",
            &[("AWS_REGION", "us-east-1"), ("CLOUD_LOGIN_CMD", &cmd)],
        );
        let mocks = Mocks::sample();
        let runs = || kludge_tab_cloud::mock::script_runs(&n);

        let (text, code) = check_text(kv.clone(), Some("dev"), &mocks.backends(), &rt).unwrap();
        assert_eq!(code, 0, "{text}");
        assert!(
            text.contains("credentials  ok    login command, expires "),
            "{text}"
        );
        assert!(!text.contains("tab-secret"), "{text}");
        assert_eq!(runs(), 1);
        let (text, _) = check_text(kv.clone(), Some("dev"), &mocks.backends(), &rt).unwrap();
        assert!(
            text.contains("credentials  ok    login command, stored, 54m left (expires "),
            "{text}"
        );
        assert_eq!(runs(), 1, "the stored set was used");

        let direct = |op: DbOp| crate::db_cmd::perform(&*kv, &op).map_err(|e| eyre!(e));
        let out = logout_text(&kv, &Logout::Profile(Some("dev".into())), direct).unwrap();
        assert_eq!(
            out,
            "removed 1 stored cloud credential set(s) for profile `dev`\n"
        );
        assert!(
            kv.get(kludge_storage::CLOUD_CREDS_TABLE, b"dev")
                .unwrap()
                .is_none()
        );
        let out = logout_text(&kv, &Logout::Profile(Some("dev".into())), direct).unwrap();
        assert_eq!(out, "no stored cloud credentials for profile `dev`\n");
        let (text, _) = check_text(kv.clone(), Some("dev"), &mocks.backends(), &rt).unwrap();
        assert!(!text.contains("stored"), "{text}");
        assert_eq!(runs(), 2, "logged in again after the logout");
        check_text(kv.clone(), Some("qa"), &mocks.backends(), &rt).unwrap();
        let out = logout_text(&kv, &Logout::All, direct).unwrap();
        assert_eq!(
            out,
            "removed 2 stored cloud credential set(s) for every profile\n"
        );
        assert_eq!(kv.len(kludge_storage::CLOUD_CREDS_TABLE).unwrap(), 0);

        // Startup (`startup_services`) prunes what expired.
        check_text(kv.clone(), Some("qa"), &mocks.backends(), &rt).unwrap();
        let later = SystemTime::now() + std::time::Duration::from_secs(56 * 60);
        assert!(kludge_tab_cloud::auth::store::prepare(&kv, SystemTime::now()).is_empty());
        assert_eq!(
            kludge_tab_cloud::auth::store::prepare(&kv, later),
            vec!["removed 1 expired cloud credential set(s)".to_string()]
        );
        assert_eq!(kv.len(kludge_storage::CLOUD_CREDS_TABLE).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
