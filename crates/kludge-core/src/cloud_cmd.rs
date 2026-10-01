//! `kludge cloud check [profile]` - resolve a profile's cloud
//! credentials and run one read-only probe per configured service
//! (`kludge_tab_cloud::check`). Opens LanceDB directly (no server
//! needed): stored temporary credentials (`cloud/creds`) are used while
//! valid, else the login runs and its set is stored - the only write.
//!
//! `kludge cloud logout [profile] | --all` removes stored credentials
//! (and compacts the table, so they leave the old Lance versions too);
//! through the server when one is up, so its sessions drop their copies.
//!
//! `kludge cloud valkey list | add <name> <url> [--aws|--manual] | rm <name>`
//! manages the Valkey connections (`cloud/valkey`) straight in LanceDB -
//! tables are opened per call, so a running server's sessions see the
//! change on their next read (`R` in the Valkey view, the next entry).

use std::io::Write;
use std::sync::Arc;
use std::time::SystemTime;

use color_eyre::eyre::eyre;
use kludge_ipc::DbOp;
use kludge_storage::{ConfigStore, EnvStore, KvStore, LanceStore};
use kludge_tab_cloud::Backends;
use kludge_tab_cloud::auth::{CloudEnv, CredCache, CredStore};
use kludge_tab_cloud::check::{self, ValkeyPick};
use kludge_tab_cloud::connections::{ConnAuth, ConnStore, ValkeyConn};

/// The check's report text and exit code for `profile` (default: the
/// `[profiles] active` one) in `kv`, probing through `backends`.
#[cfg(test)]
pub(crate) fn check_text(
    kv: Arc<dyn KvStore>,
    profile: Option<&str>,
    backends: &Backends,
    rt: &tokio::runtime::Handle,
) -> color_eyre::Result<(String, i32)> {
    check_text_with(kv, profile, backends, rt, &ValkeyPick::Default)
}

/// [`check_text`] probing the Valkey connection(s) `pick` names (the
/// stored ones from `cloud/valkey`).
pub(crate) fn check_text_with(
    kv: Arc<dyn KvStore>,
    profile: Option<&str>,
    backends: &Backends,
    rt: &tokio::runtime::Handle,
    pick: &ValkeyPick,
) -> color_eyre::Result<(String, i32)> {
    let name = profile_name(&kv, profile);
    let p = EnvStore::new(kv.clone())
        .load(&name)
        .map_err(|e| eyre!(e))?
        .ok_or_else(|| eyre!("no profile `{name}` (see `kludge profile list`)"))?;
    let env = CloudEnv::from_profile(&p);
    let conns = ConnStore::new(kv.clone()).list().map_err(|e| eyre!(e))?;
    let cache = CredCache::new().with_store(CredStore::new(kv));
    let report = rt.block_on(check::run_with(
        &env,
        backends,
        &cache,
        SystemTime::now(),
        &conns,
        pick,
    ));
    Ok((report.render(), report.exit_code()))
}

/// `kludge cloud valkey <args>` over `kv`: the lines to print.
pub(crate) fn valkey_text(kv: Arc<dyn KvStore>, args: &[String]) -> color_eyre::Result<String> {
    let store = ConnStore::new(kv);
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["list"] | [] => {
            let list = store.list().map_err(|e| eyre!(e))?;
            if list.is_empty() {
                return Ok(
                    "no Valkey connections (kludge cloud valkey add <name> <url> --aws|--manual)\n"
                        .into(),
                );
            }
            let w = list.iter().map(|c| c.name.len()).max().unwrap_or(4).max(4);
            let mut out = String::new();
            for c in list {
                out.push_str(&format!(
                    "{:<w$}  {:<6}  {}\n",
                    c.name,
                    c.auth.section(),
                    c.display_url()
                ));
            }
            Ok(out)
        }
        ["add", name, url, rest @ ..] if rest.len() <= 1 => {
            // The section; with no flag the url decides (as `n` does).
            let auth = match rest.first().copied() {
                None => ConnAuth::infer(url),
                Some("--manual" | "--url") => ConnAuth::Url,
                Some("--aws") => ConnAuth::Aws,
                Some(f) => {
                    return Err(eyre!(
                        "cloud valkey add: unknown flag `{f}` (--aws or --manual)"
                    ));
                }
            };
            let c = ValkeyConn::checked(name, url, auth).map_err(|e| eyre!(e))?;
            let had = store.get(&c.name).map_err(|e| eyre!(e))?.is_some();
            store.save(&c).map_err(|e| eyre!(e))?;
            Ok(format!(
                "{} Valkey connection `{}` ([{}], {})\n",
                if had { "replaced" } else { "added" },
                c.name,
                c.auth.section(),
                c.display_url()
            ))
        }
        ["rm", name] => {
            if store.remove(name).map_err(|e| eyre!(e))? {
                Ok(format!(
                    "removed Valkey connection `{}`\n",
                    name.to_ascii_lowercase()
                ))
            } else {
                Err(eyre!(
                    "no Valkey connection `{name}` (kludge cloud valkey list)"
                ))
            }
        }
        _ => Err(eyre!(
            "cloud valkey: list | add <name> <url> [--aws|--manual] | rm <name>"
        )),
    }
}

/// `[profile] [--valkey <name> | --all-valkey]` for `kludge cloud check`.
fn check_args(rest: &[String]) -> Option<(Option<String>, ValkeyPick)> {
    let mut profile = None;
    let mut pick = ValkeyPick::Default;
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--all-valkey" if pick == ValkeyPick::Default => pick = ValkeyPick::All,
            "--valkey" if pick == ValkeyPick::Default => {
                pick = ValkeyPick::Named(it.next()?.clone())
            }
            f if f.starts_with('-') => return None,
            p if profile.is_none() => profile = Some(p.to_string()),
            _ => return None,
        }
    }
    Some((profile, pick))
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
        (Some("check"), rest) if check_args(rest).is_some() => {
            let (profile, pick) = check_args(rest).unwrap_or_default();
            let lance =
                LanceStore::open_default(rt.clone()).map_err(|e| eyre!("lance open: {e}"))?;
            let (text, code) = check_text_with(
                Arc::new(lance),
                profile.as_deref(),
                &Backends::real(),
                &rt,
                &pick,
            )?;
            let mut out = std::io::stdout().lock();
            out.write_all(text.as_bytes())?;
            out.flush()?;
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        (Some("valkey"), rest) => {
            let lance =
                LanceStore::open_default(rt.clone()).map_err(|e| eyre!("lance open: {e}"))?;
            match valkey_text(Arc::new(lance), rest) {
                Ok(text) => {
                    print!("{text}");
                    Ok(())
                }
                Err(e) => {
                    print_help();
                    Err(e)
                }
            }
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
             kludge cloud check [profile] [--valkey <name> | --all-valkey]\n      \
                 Resolve the profile's credentials (default: the [profiles] active\n      \
                 profile), then probe each configured service read-only: S3\n      \
                 ListBuckets, DynamoDB ListTables, Valkey PING + INFO server (the\n      \
                 profile's own VALKEY_URL / VALKEY_HOST, else the first stored\n      \
                 connection; --valkey picks one, --all-valkey probes each). Prints\n      \
                 ok / fail: <error> / skip per service with timings; exits 1 when a\n      \
                 configured service fails or nothing is configured. No server needed.\n      \
                 Stored temporary credentials are used while valid (`stored, 54m\n      \
                 left`); else the login runs and its set is stored.\n  \
             kludge cloud valkey list | add <name> <url> [--aws|--manual] | rm <name>\n      \
                 The Valkey connections the Cloud tab lists, in two sections.\n      \
                 --manual (alias --url): the credentials are in the url\n      \
                 (redis[s]://user:pass@host:port/db). --aws: ElastiCache IAM auth -\n      \
                 url is host:port or rediss://[user@]host:port and the AUTH token is\n      \
                 signed with the profile's cloud credentials. No flag: the url\n      \
                 decides (user:pass@ or no user = manual, a bare host or user@ = aws).\n      \
                 Passwords are never printed.\n  \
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

    /// `kludge cloud valkey list | add | rm` round trip (passwords never
    /// printed), `check --valkey <name>` / `--all-valkey` over the stored
    /// ones, and the argument parser.
    #[test]
    fn valkey_connections_from_the_cli() {
        let (kv, dir) = crate::config_hub::tests::temp_lance("cloud-valkey");
        let rt = crate::app::test_support::runtime();
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let t = valkey_text(kv.clone(), &args(&["list"])).unwrap();
        assert!(t.starts_with("no Valkey connections"), "{t}");
        let t = valkey_text(
            kv.clone(),
            &args(&["add", "Local", "redis://u:pw-SECRET@127.0.0.1:7000"]),
        )
        .unwrap();
        assert_eq!(
            t,
            "added Valkey connection `local` ([manual], redis://u:***@127.0.0.1:7000)\n"
        );
        let t = valkey_text(
            kv.clone(),
            &args(&["add", "prod", "rediss://app@cache-1.x:6380", "--aws"]),
        )
        .unwrap();
        assert!(
            t.starts_with("added Valkey connection `prod` ([aws]"),
            "{t}"
        );
        let t = valkey_text(kv.clone(), &args(&["list"])).unwrap();
        assert_eq!(
            t,
            "local  manual  redis://u:***@127.0.0.1:7000\nprod   aws     rediss://app@cache-1.x:6380\n"
        );
        assert!(!t.contains("SECRET"));
        assert!(valkey_text(kv.clone(), &args(&["add", "x", "http://h"])).is_err());
        // --manual, --url (its alias) and no flag (the url decides).
        for (flags, want) in [
            (&["--manual"][..], "[manual]"),
            (&["--url"][..], "[manual]"),
            (&[][..], "[manual]"),
        ] {
            let mut a = vec!["add", "tmp", "redis://127.0.0.1:6390"];
            a.extend_from_slice(flags);
            let t = valkey_text(kv.clone(), &args(&a)).unwrap();
            assert!(t.contains(want), "{flags:?}: {t}");
        }
        let t = valkey_text(kv.clone(), &args(&["add", "tmp", "cache-9.x:6379"])).unwrap();
        assert!(t.contains("[aws]"), "a bare host is aws: {t}");
        valkey_text(kv.clone(), &args(&["rm", "tmp"])).unwrap();
        assert!(valkey_text(kv.clone(), &args(&["add", "profile", "redis://h"])).is_err());
        assert!(valkey_text(kv.clone(), &args(&["add", "x", "redis://h", "--nope"])).is_err());

        // The check: a profile without its own Valkey, the stored ones.
        save(
            &kv,
            "dev",
            &[
                ("AWS_REGION", "us-east-1"),
                ("AWS_ACCESS_KEY_ID", "AKIACHECK"),
                ("AWS_SECRET_ACCESS_KEY", "check-secret-never-printed"),
            ],
        );
        let mocks = Mocks::sample();
        let (text, code) = check_text_with(
            kv.clone(),
            Some("dev"),
            &mocks.backends(),
            &rt,
            &ValkeyPick::Default,
        )
        .unwrap();
        assert_eq!(code, 0, "{text}");
        assert!(
            text.contains("valkey       ok    PING: PONG"),
            "the first stored one: {text}"
        );
        let (text, _) = check_text_with(
            kv.clone(),
            Some("dev"),
            &mocks.backends(),
            &rt,
            &ValkeyPick::Named("prod".into()),
        )
        .unwrap();
        assert!(text.contains("valkey       ok"), "{text}");
        assert_eq!(
            mocks.kv.targets.lock().unwrap().last().unwrap(),
            "rediss://cache-1.x:6380 (iam) creds"
        );
        let (text, _) = check_text_with(
            kv.clone(),
            Some("dev"),
            &mocks.backends(),
            &rt,
            &ValkeyPick::All,
        )
        .unwrap();
        assert!(
            text.contains("valkey:local ok") && text.contains("valkey:prod  ok"),
            "{text}"
        );
        assert!(
            !text.contains("SECRET") && !text.contains("check-secret"),
            "{text}"
        );

        assert_eq!(
            valkey_text(kv.clone(), &args(&["rm", "LOCAL"])).unwrap(),
            "removed Valkey connection `local`\n"
        );
        assert!(valkey_text(kv.clone(), &args(&["rm", "local"])).is_err());
        assert_eq!(ConnStore::new(kv.clone()).list().unwrap().len(), 1);

        assert_eq!(check_args(&args(&[])), Some((None, ValkeyPick::Default)));
        assert_eq!(
            check_args(&args(&["qa", "--valkey", "prod"])),
            Some((Some("qa".into()), ValkeyPick::Named("prod".into())))
        );
        assert_eq!(
            check_args(&args(&["--all-valkey"])),
            Some((None, ValkeyPick::All))
        );
        assert_eq!(check_args(&args(&["--valkey"])), None);
        assert_eq!(check_args(&args(&["a", "b"])), None);
        assert_eq!(check_args(&args(&["--all-valkey", "--valkey", "x"])), None);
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
