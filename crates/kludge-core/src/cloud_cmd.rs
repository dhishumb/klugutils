//! `kludge cloud check [profile]` - resolve a profile's cloud
//! credentials and run one read-only probe per configured service
//! (`kludge_tab_cloud::check`). Reads LanceDB directly (concurrent
//! readers are fine, no server needed) and writes nothing: no
//! first-start `prepare`, credentials kept in memory only.

use std::io::Write;
use std::sync::Arc;
use std::time::SystemTime;

use color_eyre::eyre::eyre;
use kludge_storage::{ConfigStore, EnvStore, KvStore, LanceStore};
use kludge_tab_cloud::Backends;
use kludge_tab_cloud::auth::{CloudEnv, CredCache};
use kludge_tab_cloud::check;

/// The check's report text and exit code for `profile` (default: the
/// `[profiles] active` one) in `kv`, probing through `backends`.
pub(crate) fn check_text(
    kv: Arc<dyn KvStore>,
    profile: Option<&str>,
    backends: &Backends,
    rt: &tokio::runtime::Handle,
) -> color_eyre::Result<(String, i32)> {
    let name = match profile {
        Some(p) => p.to_string(),
        None => crate::config_hub::load_snapshot(
            &ConfigStore::new(kv.clone()),
            &crate::config_hub::Overrides::from_env(),
        )
        .config
        .profiles
        .starting_profile()
        .to_string(),
    };
    let p = EnvStore::new(kv)
        .load(&name)
        .map_err(|e| eyre!(e))?
        .ok_or_else(|| eyre!("no profile `{name}` (see `kludge profile list`)"))?;
    let env = CloudEnv::from_profile(&p);
    let cache = CredCache::new();
    let report = rt.block_on(check::run(&env, backends, &cache, SystemTime::now()));
    Ok((report.render(), report.exit_code()))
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
                 configured service fails or nothing is configured. No server needed;\n      \
                 nothing is written.\n\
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
}
