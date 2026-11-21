//! `kludge cloud check [profile]` - resolve a profile's cloud
//! credentials and run one read-only probe per configured service
//! (`kludge_tab_cloud::check`; Lambda `ListFunctions`, or `GetFunction`
//! of each `LAMBDA_FUNCTIONS` name; with `VAULT_ADDRESS`, the Vault
//! login and a top-level `LIST`). Opens the store directly (no server
//! needed): stored temporary credentials (`cloud/creds`) are used while
//! valid, else the login runs and its set is stored - the only write.
//!
//! `kludge cloud login [profile] [--vault]` (`quick::run_login`) resolves
//! the credentials the same way and stops there (no probe, no AWS call);
//! `--vault` adds Vault's AWS IAM login, its token kept in memory only.
//!
//! `kludge cloud logout [profile] | --all` removes stored credentials
//! (and compacts the table, handing the freed pages back - the rows are
//! zeroed on delete);
//! through the server when one is up, so its sessions drop their copies.
//!
//! `kludge cloud valkey list | add <name> --aws|--manual --host <h>
//! [--port <p>] [--user <u>] [--password-stdin] [--iam [--cache <name>]
//! [--serverless]]
//! [--tls|--no-tls] [--timeout <ms>] [--db <n>] | add <name> <url>
//! [--aws|--manual] | rm
//! <name>` manages the Valkey connections: `[manual]` rows in
//! `cloud/valkey` straight in the store (read per call, so a running
//! server's sessions see the change on their next read: `R` in
//! the Valkey view, the next entry); `--aws --iam` is an
//! `ELASTICACHE_CACHES` entry of the active profile instead (through the
//! server's `EnvPut` when one runs), and `--aws` with a password a
//! `[manual]` row with TLS on. With no server running, the first
//! `valkey` command converts the old typed `[aws]` rows once
//! (`connections::convert_aws_rows`; a server does it on a session's
//! first Valkey view).

use std::io::Write;
use std::sync::Arc;
use std::time::SystemTime;

use color_eyre::eyre::eyre;
use kludge_ipc::DbOp;
use kludge_storage::{ConfigStore, EnvStore, KvStore};
use kludge_tab_cloud::Backends;
use kludge_tab_cloud::auth::{CloudEnv, CredCache, CredStore};
use kludge_tab_cloud::check::{self, ValkeyPick};
use kludge_tab_cloud::connections::{ConnAuth, ConnStore, ValkeyConn};
use kludge_tab_cloud::elasticache::{self, CacheEntry};

/// The quick-access reads: `s3 ls / get`, `ddb ls / scan / get`, `valkey
/// keys / get`, `vault ls`.
pub(crate) mod quick;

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
    let shared = EnvStore::new(kv.clone())
        .load(kludge_storage::SHARED_PROFILE)
        .map_err(|e| eyre!(e))?;
    let env = CloudEnv::from_profile(&p).with_shared(shared.as_ref());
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

/// The `add` syntax, for errors.
pub(crate) const VALKEY_ADD_USAGE: &str = "cloud valkey add <name> --aws|--manual --host <h> [--port <p>] [--user <u>] [--password-stdin] [--iam [--cache <name>] [--serverless]] [--tls|--no-tls] [--timeout <ms>] [--db <n>], or add <name> <url> [--aws|--manual] [--iam [--cache <name>] [--serverless]]";

/// `kludge cloud valkey add <name> ...`: the connection the flags (or the
/// URL) describe. `read_stdin` gives the password for `--password-stdin`.
fn valkey_add(
    name: &str,
    rest: &[&str],
    read_stdin: impl FnOnce() -> std::io::Result<String>,
) -> color_eyre::Result<ValkeyConn> {
    let mut url: Option<&str> = None;
    let mut auth: Option<ConnAuth> = None;
    let mut host = None;
    let mut port = None;
    let mut user = None;
    let mut tls: Option<bool> = None;
    let mut timeout = None;
    let mut db = None;
    let mut password_stdin = false;
    let mut iam = false;
    let mut cache = None;
    let mut serverless = false;
    let mut it = rest.iter().copied();
    fn value<'a>(flag: &str, v: Option<&'a str>) -> color_eyre::Result<&'a str> {
        v.ok_or_else(|| eyre!("cloud valkey add: {flag} needs a value ({VALKEY_ADD_USAGE})"))
    }
    let number = |flag: &str, v: &str| {
        v.parse::<u64>()
            .map_err(|_| eyre!("cloud valkey add: {flag} `{v}` is not a number"))
    };
    while let Some(a) = it.next() {
        match a {
            "--aws" | "--manual" | "--url" if auth.is_some() => {
                return Err(eyre!("cloud valkey add: one of --aws / --manual"));
            }
            "--aws" => auth = Some(ConnAuth::Aws),
            "--manual" | "--url" => auth = Some(ConnAuth::Manual),
            "--host" => host = Some(value(a, it.next())?),
            "--port" => {
                let v = value(a, it.next())?;
                port = Some(
                    v.parse::<u16>()
                        .ok()
                        .filter(|p| *p != 0)
                        .ok_or_else(|| eyre!("cloud valkey add: --port `{v}`: 1..65535"))?,
                );
            }
            "--user" => user = Some(value(a, it.next())?),
            "--password-stdin" => password_stdin = true,
            "--iam" => iam = true,
            "--cache" => cache = Some(value(a, it.next())?),
            "--serverless" => serverless = true,
            "--tls" => tls = Some(true),
            "--no-tls" => tls = Some(false),
            "--timeout" => {
                let v = value(a, it.next())?;
                timeout = Some(u32::try_from(number(a, v)?).unwrap_or(u32::MAX));
            }
            "--db" => {
                let v = value(a, it.next())?;
                db = Some(u32::try_from(number(a, v)?).unwrap_or(u32::MAX));
            }
            f if f.starts_with('-') => {
                return Err(eyre!(
                    "cloud valkey add: unknown flag `{f}` ({VALKEY_ADD_USAGE})"
                ));
            }
            u if url.is_none() => url = Some(u),
            extra => {
                return Err(eyre!(
                    "cloud valkey add: unexpected `{extra}` ({VALKEY_ADD_USAGE})"
                ));
            }
        }
    }
    let mut c = match (url, host) {
        (Some(_), Some(_)) => {
            return Err(eyre!("cloud valkey add: a url or --host, not both"));
        }
        // The url form: no section flag = the url decides (as before).
        (Some(u), None) => {
            ValkeyConn::from_url(name, u, auth.unwrap_or_else(|| ConnAuth::infer(u)))
                .map_err(|e| eyre!(e))?
        }
        (None, Some(h)) => {
            let auth = auth.ok_or_else(|| {
                eyre!("cloud valkey add: --aws (ElastiCache: password, or --iam) or --manual (user / password)")
            })?;
            ValkeyConn::new(name, auth, h)
        }
        (None, None) => return Err(eyre!("{VALKEY_ADD_USAGE}")),
    };
    let aws = c.auth == ConnAuth::Aws;
    if let Some(p) = port {
        c.port = p;
    }
    if let Some(u) = user {
        c.user = Some(u.to_string());
    }
    if let Some(t) = timeout {
        c.timeout_ms = t;
    }
    match tls {
        Some(false) if aws => {
            return Err(eyre!("cloud valkey add: --aws is always TLS (no --no-tls)"));
        }
        Some(t) => c.tls = t,
        None => {}
    }
    if let Some(d) = db {
        if aws {
            return Err(eyre!("cloud valkey add: --db is for --manual connections"));
        }
        c.db = Some(d);
    }
    if iam {
        if !aws {
            return Err(eyre!("cloud valkey add: --iam is for --aws connections"));
        }
        if password_stdin {
            return Err(eyre!(
                "cloud valkey add: --iam has no password (the token is signed with the profile's credentials)"
            ));
        }
        c.iam = true;
        c.password = None;
    }
    if let Some(name) = cache {
        if !(aws && iam) {
            return Err(eyre!(
                "cloud valkey add: --cache is for --aws --iam connections (the cache the IAM token is signed for)"
            ));
        }
        c.cache = Some(name.to_string());
    }
    if serverless {
        if !(aws && iam) {
            return Err(eyre!(
                "cloud valkey add: --serverless is for --aws --iam connections (the IAM token's ResourceType=ServerlessCache)"
            ));
        }
        c.serverless = true;
    }
    if password_stdin {
        let text = read_stdin()?;
        let pw = text.lines().next().unwrap_or("").to_string();
        c.password = Some(pw);
    }
    c.checked().map_err(|e| eyre!(e))
}

/// Where `kludge cloud valkey` writes a profile: straight to the store,
/// or through the running server (`EnvPut`), so its sessions see it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProfileWrites {
    Direct,
    Server,
}

/// Set `pairs` in the env part of `profile` (made when missing). Direct:
/// an `ELASTICACHE_CACHES` copy in the http part is dropped, so the env
/// one is what is read.
fn put_profile(
    kv: &Arc<dyn KvStore>,
    how: ProfileWrites,
    profile: &str,
    pairs: &[(String, String)],
) -> color_eyre::Result<()> {
    match how {
        ProfileWrites::Server => {
            let text: String = pairs
                .iter()
                .map(|(k, v)| kludge_storage::dotenv_line(k, v) + "\n")
                .collect();
            crate::client::env_put(profile, kludge_storage::Section::Env, &text).map(|_| ())
        }
        ProfileWrites::Direct => {
            let store = EnvStore::new(kv.clone());
            let mut p = store
                .load(profile)
                .map_err(|e| eyre!(e))?
                .unwrap_or_else(|| kludge_storage::EnvProfile::new(profile));
            for (k, v) in pairs {
                if k == elasticache::PROFILE_KEY {
                    p.remove(kludge_storage::Section::Http, k);
                }
                p.set(kludge_storage::Section::Env, k, v);
            }
            store.save(&p).map_err(|e| eyre!(e))
        }
    }
}

/// `profile`'s `ELASTICACHE_CACHES` entries and its own `VALKEY_USER`.
fn profile_entries(
    kv: &Arc<dyn KvStore>,
    profile: &str,
) -> color_eyre::Result<(Vec<CacheEntry>, Option<String>)> {
    let p = EnvStore::new(kv.clone())
        .load(profile)
        .map_err(|e| eyre!(e))?;
    Ok(match p {
        Some(p) => {
            let env = CloudEnv::from_profile(&p);
            (
                elasticache::stored_entries(&p),
                env.own("VALKEY_USER").map(str::to_string),
            )
        }
        None => (Vec::new(), None),
    })
}

/// `kludge cloud valkey <args>` over `kv`: the lines to print.
/// `read_stdin` is read only for `add ... --password-stdin`. Profiles are
/// written straight to the store, and the typed `[aws]` rows converted
/// first (the tests'; [`run`] passes how).
#[cfg(test)]
pub(crate) fn valkey_text(
    kv: Arc<dyn KvStore>,
    args: &[String],
    read_stdin: impl FnOnce() -> std::io::Result<String>,
) -> color_eyre::Result<String> {
    valkey_text_with(kv, args, read_stdin, ProfileWrites::Direct)
}

/// [`valkey_text`] writing profiles `how`; the conversion of the typed
/// `[aws]` rows runs only for [`ProfileWrites::Direct`] (with a server up,
/// its first session's Valkey view does it).
pub(crate) fn valkey_text_with(
    kv: Arc<dyn KvStore>,
    args: &[String],
    read_stdin: impl FnOnce() -> std::io::Result<String>,
    how: ProfileWrites,
) -> color_eyre::Result<String> {
    let store = ConnStore::new(kv.clone());
    let mut out = String::new();
    if how == ProfileWrites::Direct
        && let Some(c) =
            kludge_tab_cloud::connections::convert_aws_rows(&store, &EnvStore::new(kv.clone()))
                .map_err(|e| eyre!(e))?
    {
        out.push_str(&c.note());
        out.push('\n');
    }
    let active = profile_name(&kv, None);
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["list"] | [] => {
            let list = store.list().map_err(|e| eyre!(e))?;
            let (entries, user) = profile_entries(&kv, &active)?;
            if list.is_empty() && entries.is_empty() {
                out.push_str(
                    "no Valkey connections (kludge cloud valkey add <name> --aws|--manual --host <h>)\n",
                );
                return Ok(out);
            }
            let addr = |c: &ValkeyConn| match c.db {
                Some(d) => format!("{}:{}/{d}", c.host, c.port),
                None => format!("{}:{}", c.host, c.port),
            };
            let names = entries.iter().map(|e| e.cache_name().len());
            let w = list
                .iter()
                .map(|c| c.name.len())
                .chain(names)
                .max()
                .unwrap_or(4)
                .max(4);
            let aw = list
                .iter()
                .map(|c| addr(c).len())
                .chain(entries.iter().map(|e| e.endpoint().len()))
                .max()
                .unwrap_or(4);
            // Never the password.
            for c in list {
                let mut line = format!(
                    "{:<w$}  {:<6}  {:<aw$}  {:<3}  {:<3}  {}",
                    c.name,
                    c.auth.section(),
                    addr(&c),
                    if c.tls { "tls" } else { "-" },
                    if c.iam { "iam" } else { "-" },
                    c.user.as_deref().unwrap_or("-")
                );
                if let Some(cache) = &c.cache {
                    line.push_str(&format!("  cache {cache}"));
                }
                if c.serverless {
                    line.push_str("  serverless");
                }
                out.push_str(line.trim_end());
                out.push('\n');
            }
            // The profile's ElastiCache entries (IAM auth, TLS).
            for e in &entries {
                let line = format!(
                    "{:<w$}  {:<6}  {:<aw$}  tls  iam  {}  (profile {active})",
                    e.cache_name(),
                    "aws",
                    e.endpoint(),
                    user.as_deref().unwrap_or("-")
                );
                out.push_str(&line);
                out.push('\n');
            }
            Ok(out)
        }
        ["add", name, rest @ ..] => {
            let c = valkey_add(name, rest, read_stdin)?;
            match (c.auth, c.iam) {
                // An ElastiCache cache with IAM auth: a profile entry.
                (ConnAuth::Aws, true) => {
                    let label = c.cache.clone().unwrap_or_else(|| c.name.clone());
                    let derived = elasticache::derive_name(&c.host);
                    let entry = CacheEntry {
                        name: (label != derived).then_some(label),
                        host: c.host.clone(),
                        port: c.port,
                    };
                    let (mut entries, user) = profile_entries(&kv, &active)?;
                    let had = match entries
                        .iter()
                        .position(|e| e.endpoint() == entry.endpoint())
                    {
                        Some(i) => {
                            entries[i] = entry.clone();
                            true
                        }
                        None => {
                            entries.push(entry.clone());
                            false
                        }
                    };
                    let mut pairs = vec![(
                        elasticache::PROFILE_KEY.to_string(),
                        elasticache::entries_value(&entries),
                    )];
                    let mut tail = String::new();
                    match (&c.user, &user) {
                        (Some(u), None) => {
                            pairs.push(("VALKEY_USER".into(), u.clone()));
                            tail = format!(", VALKEY_USER {u}");
                        }
                        (Some(u), Some(have)) if u != have => {
                            tail = format!(" (VALKEY_USER stays {have}; --user {u} not kept)");
                        }
                        _ => {}
                    }
                    put_profile(&kv, how, &active, &pairs)?;
                    out.push_str(&format!(
                        "{} `{}` in profile `{active}`'s ELASTICACHE_CACHES ([aws], {} IAM auth){tail}\n",
                        if had { "replaced" } else { "added" },
                        entry.text(),
                        entry.cache_name(),
                    ));
                }
                // A password ElastiCache connection is a manual one (TLS).
                (ConnAuth::Aws, false) => {
                    let m = ValkeyConn {
                        auth: ConnAuth::Manual,
                        tls: true,
                        ..c
                    };
                    let had = store.get(&m.name).map_err(|e| eyre!(e))?.is_some();
                    store.save(&m).map_err(|e| eyre!(e))?;
                    out.push_str(&format!(
                        "{} Valkey connection `{}` ([manual], {}) - an ElastiCache password connection is a [manual] row with TLS\n",
                        if had { "replaced" } else { "added" },
                        m.name,
                        m.display()
                    ));
                }
                (ConnAuth::Manual, _) => {
                    let had = store.get(&c.name).map_err(|e| eyre!(e))?.is_some();
                    store.save(&c).map_err(|e| eyre!(e))?;
                    out.push_str(&format!(
                        "{} Valkey connection `{}` ([{}], {})\n",
                        if had { "replaced" } else { "added" },
                        c.name,
                        c.auth.section(),
                        c.display()
                    ));
                }
            }
            Ok(out)
        }
        ["rm", name] => {
            if store.remove(name).map_err(|e| eyre!(e))? {
                out.push_str(&format!(
                    "removed Valkey connection `{}`\n",
                    name.to_ascii_lowercase()
                ));
                return Ok(out);
            }
            // Else an `ELASTICACHE_CACHES` entry of the active profile.
            let (mut entries, _) = profile_entries(&kv, &active)?;
            let n = name.to_ascii_lowercase();
            let before = entries.len();
            entries.retain(|e| e.cache_name() != n);
            if entries.len() == before {
                return Err(eyre!(
                    "no Valkey connection `{name}` (kludge cloud valkey list)"
                ));
            }
            put_profile(
                &kv,
                how,
                &active,
                &[(
                    elasticache::PROFILE_KEY.to_string(),
                    elasticache::entries_value(&entries),
                )],
            )?;
            out.push_str(&format!(
                "removed `{n}` from profile `{active}`'s ELASTICACHE_CACHES\n"
            ));
            Ok(out)
        }
        _ => Err(eyre!(
            "cloud valkey: list | add <name> --aws|--manual --host <h> [...] | add <name> <url> [--aws|--manual] | rm <name>"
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
            let kv: Arc<dyn KvStore> = crate::config_cmd::open_db()?.kv;
            // The CLI's own hub (no server here): its clients and pool.
            let hub = kludge_tab_cloud::hub::CloudHub::new(kv.clone());
            let (text, code) =
                check_text_with(kv, profile.as_deref(), &hub.backends(), &rt, &pick)?;
            let mut out = std::io::stdout().lock();
            out.write_all(text.as_bytes())?;
            out.flush()?;
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        (Some("login"), rest) => quick::run_login(rt, rest),
        (Some(service @ ("s3" | "ddb" | "vault")), rest) => quick::run(rt, service, rest),
        (Some("valkey"), rest) if rest.first().is_some_and(|v| quick::is_verb("valkey", v)) => {
            quick::run(rt, "valkey", rest)
        }
        (Some("valkey"), rest) => {
            let kv = crate::config_cmd::open_db()?.kv;
            let stdin = || std::io::read_to_string(std::io::stdin());
            let how = if crate::server::server_running() {
                ProfileWrites::Server
            } else {
                ProfileWrites::Direct
            };
            match valkey_text_with(kv, rest, stdin, how) {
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
            let kv: Arc<dyn KvStore> = crate::config_cmd::open_db()?.kv;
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
                 left`); else the login runs and its set is stored. A profile that\n      \
                 names its buckets (S3_BUCKETS, else AWS_S3_BUCKET_PREFIXES) / tables\n      \
                 (DYNAMODB_TABLES, else AWS_DYNAMODB_TABLES) is never listed: the\n      \
                 first named bucket (ListObjectsV2, one key) / table (DescribeTable)\n      \
                 is probed instead.\n      \
                 A lambda line: ListFunctions (the count), or with LAMBDA_FUNCTIONS\n      \
                 GetFunction of each named function; a refused list is a skip.\n      \
                 With VAULT_ADDRESS set, a vault line: the AWS IAM login and a LIST\n      \
                 of the KV top level (never a secret read) - address, role, lease.\n  \
             kludge cloud valkey list | add <name> <url> [--aws|--manual] | rm <name>\n      \
                 The Valkey connections the Cloud tab lists, in two sections.\n      \
                 --manual (alias --url): a [manual] row, the credentials in the url\n      \
                 (redis[s]://user:pass@host:port/db). --aws --iam: an ElastiCache\n      \
                 cache, written to the active profile's ELASTICACHE_CACHES as\n      \
                 <name>=host:port (--cache <name> names the cache the IAM token is\n      \
                 signed for; --user sets VALKEY_USER when the profile has none;\n      \
                 serverless is read from the host). --aws with a password (the\n      \
                 cluster's auth token): a [manual] row with TLS. The Cloud tab also\n      \
                 lists the caches the profile's credentials can describe. Field form:\n      \
                 add <name> --aws|--manual --host <h> [--port] [--user]\n      \
                 [--password-stdin] [--iam [--cache <name>] [--serverless]]. No flag: the url\n      \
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
    eprintln!(
        "\nQUICK ACCESS (read-only, whatever [cloud] allow_writes says; `kl cloud s3 ls`\n\
         is the subcommand, `kl cloud` the tab; --json on each, exit 1 when it failed):"
    );
    for u in quick::help_lines() {
        let mut lines = u.lines();
        if let Some(first) = lines.next() {
            eprintln!("  {first}");
        }
        for l in lines {
            eprintln!("      {}", l.trim_start());
        }
    }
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
        let (kv, dir) = crate::config_hub::tests::temp_store("cloud-check");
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
            "lambda       ok    ListFunctions: 3 functions",
            "result: ok",
        ] {
            assert!(text.contains(want), "{want}:\n{text}");
        }
        assert!(!text.contains("elasticache"), "no describes:\n{text}");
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

        // VAULT_ADDRESS set: the vault line (the login and the top level
        // of the fake Vault on loopback), no secret read, no token shown.
        let f = kludge_tab_cloud::mock::vault_fake(kludge_tab_cloud::mock::VaultState::sample());
        let mut with_vault = full.to_vec();
        with_vault.push(("VAULT_ADDRESS", f.address.as_str()));
        with_vault.push(("CLOUD_ROLE", kludge_tab_cloud::mock::VAULT_ROLE_ARN));
        save(&kv, "vault", &with_vault);
        let (text, code) = check_text(kv.clone(), Some("vault"), &mocks.backends(), &rt).unwrap();
        assert_eq!(code, 0, "{text}");
        assert!(
            text.contains(&format!(
                "vault        ok    {} role 111111111111_reader lease 59m, top level: 2 entries",
                f.address
            )),
            "{text}"
        );
        assert!(
            !text.contains("hvs.") && !text.contains("check-secret"),
            "{text}"
        );
        assert!(
            !f.lines().iter().any(|l| l.contains("/data/")),
            "{:?}",
            f.lines()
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
        let (kv, dir) = crate::config_hub::tests::temp_store("cloud-valkey");
        let rt = crate::app::test_support::runtime();
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let no_stdin =
            || -> std::io::Result<String> { panic!("stdin read without --password-stdin") };
        let run = |a: &[&str]| valkey_text(kv.clone(), &args(a), no_stdin);
        let t = run(&["list"]).unwrap();
        assert!(t.starts_with("no Valkey connections"), "{t}");
        let t = run(&["add", "Local", "redis://u:pw-SECRET@127.0.0.1:7000"]).unwrap();
        assert_eq!(
            t,
            "added Valkey connection `local` ([manual], 127.0.0.1:7000)\n"
        );
        // `--aws --iam`: an ELASTICACHE_CACHES entry of the active profile
        // (`local`), its user the profile's VALKEY_USER - no row.
        let t = run(&[
            "add",
            "prod",
            "rediss://app@cache-1.x:6380",
            "--aws",
            "--iam",
        ])
        .unwrap();
        assert_eq!(
            t,
            "added `prod=cache-1.x:6380` in profile `local`'s ELASTICACHE_CACHES ([aws], prod IAM auth), VALKEY_USER app\n"
        );
        let store = ConnStore::new(kv.clone());
        assert!(store.get("prod").unwrap().is_none(), "no connection row");
        let local = EnvStore::new(kv.clone()).load("local").unwrap().unwrap();
        assert_eq!(
            local
                .get(Section::Env, "ELASTICACHE_CACHES")
                .map(|v| v.value.as_str()),
            Some("prod=cache-1.x:6380")
        );
        assert_eq!(
            local
                .get(Section::Env, "VALKEY_USER")
                .map(|v| v.value.as_str()),
            Some("app")
        );
        let t = run(&["list"]).unwrap();
        assert_eq!(
            t,
            "local  manual  127.0.0.1:7000  -    -    u\nprod   aws     cache-1.x:6380  tls  iam  app  (profile local)\n"
        );
        assert!(!t.contains("SECRET"));
        assert!(run(&["add", "x", "http://h"]).is_err());
        // --manual, --url (its alias) and no flag (the url decides).
        for (flags, want) in [
            (&["--manual"][..], "[manual]"),
            (&["--url"][..], "[manual]"),
            (&[][..], "[manual]"),
        ] {
            let mut a = vec!["add", "tmp", "redis://127.0.0.1:6390"];
            a.extend_from_slice(flags);
            let t = run(&a).unwrap();
            assert!(t.contains(want), "{flags:?}: {t}");
        }
        // A bare host is aws; with no --iam a password connection: manual,
        // TLS on.
        let t = run(&["add", "tmp", "cache-9.x:6379"]).unwrap();
        assert!(
            t.contains("([manual], cache-9.x:6379 tls) - an ElastiCache password connection"),
            "{t}"
        );
        run(&["rm", "tmp"]).unwrap();
        assert!(run(&["add", "profile", "redis://h"]).is_err());
        assert!(run(&["add", "x", "redis://h", "--nope"]).is_err());

        // The field flags and the URL form store the same row.
        let row = |n: &str| store.get(n).unwrap().unwrap().to_json();
        run(&[
            "add",
            "u1",
            "rediss://me:p%40ss@10.0.0.5:6380/2",
            "--manual",
        ])
        .unwrap();
        let t = valkey_text(
            kv.clone(),
            &args(&[
                "add",
                "f1",
                "--manual",
                "--host",
                "10.0.0.5",
                "--port",
                "6380",
                "--user",
                "me",
                "--password-stdin",
                "--tls",
                "--db",
                "2",
            ]),
            || Ok("p@ss\n".to_string()),
        )
        .unwrap();
        assert!(t.contains("([manual], 10.0.0.5:6380/2 tls)"), "{t}");
        let (mut a, mut b) = (row("u1"), row("f1"));
        a["name"] = "-".into();
        b["name"] = "-".into();
        assert_eq!(a, b, "same row either way");
        assert_eq!(a["password"], "p@ss");
        run(&["add", "u2", "rediss://svc@cache-2.x:6379", "--aws"]).unwrap();
        run(&["add", "f2", "--aws", "--host", "cache-2.x", "--user", "svc"]).unwrap();
        let (mut a, mut b) = (row("u2"), row("f2"));
        a["name"] = "-".into();
        b["name"] = "-".into();
        assert_eq!(a, b);
        assert_eq!(
            (a["auth"].clone(), a["tls"].clone(), a["port"].clone()),
            ("manual".into(), true.into(), 6379.into())
        );
        // --aws with a password (the cluster's auth token), no user; and
        // --iam with a user.
        let t = valkey_text(
            kv.clone(),
            &args(&[
                "add",
                "a1",
                "--aws",
                "--host",
                "cache-3.x",
                "--password-stdin",
            ]),
            || Ok("AUTH-TOK\n".to_string()),
        )
        .unwrap();
        assert!(t.contains("([manual], cache-3.x:6379 tls)"), "{t}");
        let a1 = store.get("a1").unwrap().unwrap();
        assert_eq!(
            (a1.auth, a1.tls, a1.user.as_deref(), a1.password.as_deref()),
            (ConnAuth::Manual, true, None, Some("AUTH-TOK"))
        );
        run(&[
            "add",
            "a2",
            "--aws",
            "--host",
            "cache-3.x",
            "--user",
            "app",
            "--iam",
        ])
        .unwrap();
        assert!(store.get("a2").unwrap().is_none(), "a profile entry");
        let t = run(&["list"]).unwrap();
        assert!(
            t.contains("a1     manual  cache-3.x:6379   tls  -    -\n"),
            "{t}"
        );
        assert!(
            t.contains("a2     aws     cache-3.x:6379   tls  iam  app  (profile local)\n"),
            "{t}"
        );
        assert!(!t.contains("AUTH-TOK"), "{t}");
        run(&["rm", "a1"]).unwrap();
        assert_eq!(
            run(&["rm", "a2"]).unwrap(),
            "removed `a2` from profile `local`'s ELASTICACHE_CACHES\n"
        );
        // A timeout, and the refusals.
        run(&[
            "add",
            "f3",
            "--manual",
            "--host",
            "h",
            "--timeout",
            "250",
            "--no-tls",
        ])
        .unwrap();
        assert_eq!(row("f3")["timeout_ms"], 250);
        assert_eq!(row("f3")["tls"], false);
        for bad in [
            &["add", "z", "--host", "h"][..],
            &["add", "z", "--manual"][..],
            &["add", "z", "--manual", "--host", "h", "--port", "0"][..],
            &["add", "z", "--manual", "--host", "h", "--port"][..],
            &["add", "z", "--manual", "--host", "h", "--timeout", "50"][..],
            &["add", "z", "--aws", "--host", "h", "--no-tls"][..],
            &[
                "add",
                "z",
                "--aws",
                "--host",
                "h",
                "--iam",
                "--password-stdin",
            ][..],
            &["add", "z", "--manual", "--host", "h", "--iam"][..],
            &["add", "z", "--aws", "--manual", "--host", "h"][..],
            &["add", "z", "redis://h", "--host", "h"][..],
        ] {
            assert!(run(bad).is_err(), "{bad:?}");
        }
        // `list` never prints a password.
        let t = run(&["list"]).unwrap();
        assert!(
            !t.contains("SECRET") && !t.contains("p@ss") && !t.contains("p%40ss"),
            "{t}"
        );
        assert!(
            t.contains("f1     manual  10.0.0.5:6380/2  tls  -    me\n"),
            "{t}"
        );
        for n in ["u1", "f1", "u2", "f2", "f3"] {
            run(&["rm", n]).unwrap();
        }

        // The check: a profile without its own Valkey, the stored ones and
        // its ELASTICACHE_CACHES.
        save(
            &kv,
            "dev",
            &[
                ("AWS_REGION", "us-east-1"),
                ("AWS_ACCESS_KEY_ID", "AKIACHECK"),
                ("AWS_SECRET_ACCESS_KEY", "check-secret-never-printed"),
                ("ELASTICACHE_CACHES", "prod=cache-1.x:6380"),
                ("VALKEY_USER", "app"),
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
            text.contains("valkey:local ok") && text.contains("valkey:aws:prod ok"),
            "{text}"
        );
        assert!(
            !text.contains("SECRET") && !text.contains("check-secret"),
            "{text}"
        );

        assert_eq!(
            run(&["rm", "LOCAL"]).unwrap(),
            "removed Valkey connection `local`\n"
        );
        assert!(run(&["rm", "local"]).is_err());
        assert_eq!(ConnStore::new(kv.clone()).list().unwrap().len(), 0);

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

    /// Third addendum: with no server, the first `kludge cloud valkey`
    /// command converts the typed `[aws]` rows once (IAM ones into the
    /// `shared` profile's ELASTICACHE_CACHES, password ones into
    /// `[manual]`) and says so; the next says nothing.
    #[test]
    fn valkey_cli_converts_typed_aws_rows_once() {
        let (kv, dir) = crate::config_hub::tests::temp_store("cloud-convert");
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let no_stdin =
            || -> std::io::Result<String> { panic!("stdin read without --password-stdin") };
        let run = |a: &[&str]| valkey_text(kv.clone(), &args(a), no_stdin);
        let store = ConnStore::new(kv.clone());
        store
            .save(&ValkeyConn {
                iam: true,
                user: Some("app".into()),
                ..ValkeyConn::new(
                    "prod",
                    ConnAuth::Aws,
                    "master.prod.abc.use1.cache.amazonaws.com",
                )
            })
            .unwrap();
        store
            .save(&ValkeyConn {
                password: Some("TOK-SECRET".into()),
                ..ValkeyConn::new("tok", ConnAuth::Aws, "cache-3.x")
            })
            .unwrap();
        let t = run(&["list"]).unwrap();
        assert!(
            t.starts_with(
                "valkey: converted 1 aws connection(s) into ELASTICACHE_CACHES (shared), 1 into [manual]; VALKEY_USER app set in shared\n"
            ),
            "{t}"
        );
        assert!(
            t.contains("tok   manual  cache-3.x:6379  tls  -    -\n"),
            "{t}"
        );
        assert!(!t.contains("TOK-SECRET"), "{t}");
        let shared = EnvStore::new(kv.clone())
            .load(kludge_storage::SHARED_PROFILE)
            .unwrap()
            .unwrap();
        assert_eq!(
            shared
                .get(Section::Env, "ELASTICACHE_CACHES")
                .map(|v| v.value.as_str()),
            Some("master.prod.abc.use1.cache.amazonaws.com")
        );
        let t = run(&["list"]).unwrap();
        assert!(!t.contains("converted"), "once: {t}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `kludge cloud check` over a login command: the first run logs in
    /// and stores the set, the next says `stored, 54m left` without
    /// running the command; `logout` removes the row (then the check logs
    /// in again), `--all` every row; startup's prune drops expired rows.
    #[test]
    fn check_uses_stored_credentials_and_logout_removes_them() {
        let (kv, dir) = crate::config_hub::tests::temp_store("cloud-stored");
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

    /// `add ... --aws --iam --serverless` stores the flag (the IAM token's
    /// `ResourceType=ServerlessCache`), `list` says it, and it is refused
    /// without `--aws --iam`.
    #[test]
    fn valkey_serverless_flag() {
        let (kv, dir) = crate::config_hub::tests::temp_store("cloud-serverless");
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let no_stdin =
            || -> std::io::Result<String> { panic!("stdin read without --password-stdin") };
        let run = |a: &[&str]| valkey_text(kv.clone(), &args(a), no_stdin);
        let t = run(&[
            "add",
            "sls",
            "--aws",
            "--host",
            "my-cache-x1.serverless.use1.cache.amazonaws.com",
            "--user",
            "app",
            "--iam",
            "--serverless",
        ])
        .unwrap();
        // A profile entry; serverless is read from the host.
        assert!(
            t.contains("`sls=my-cache-x1.serverless.use1.cache.amazonaws.com` in profile `local`'s ELASTICACHE_CACHES"),
            "{t}"
        );
        let store = ConnStore::new(kv.clone());
        assert!(store.get("sls").unwrap().is_none());
        let e = &kludge_tab_cloud::elasticache::stored_entries(
            &EnvStore::new(kv.clone()).load("local").unwrap().unwrap(),
        )[0];
        assert!(e.serverless() && e.cache_name() == "sls");
        let t = run(&["list"]).unwrap();
        assert!(t.contains("  tls  iam  app  (profile local)\n"), "{t}");
        for bad in [
            &["add", "z", "--aws", "--host", "h", "--serverless"][..],
            &["add", "z", "--manual", "--host", "h", "--serverless"][..],
        ] {
            let e = run(bad).unwrap_err();
            assert!(
                e.to_string().contains("--serverless is for --aws --iam"),
                "{e}"
            );
        }
        assert!(store.get("z").unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `add ... --aws --iam --cache <name>` stores the cache name (the
    /// IAM token is signed for it), `list` shows it, and `--cache`
    /// without `--aws --iam` is refused; `check` on a profile with
    /// `S3_BUCKETS` / `DYNAMODB_TABLES` probes the first configured
    /// bucket / table and says so.
    #[test]
    fn valkey_cache_flag_and_the_scoped_check() {
        let (kv, dir) = crate::config_hub::tests::temp_store("cloud-cache");
        let rt = crate::app::test_support::runtime();
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let no_stdin =
            || -> std::io::Result<String> { panic!("stdin read without --password-stdin") };
        let run = |a: &[&str]| valkey_text(kv.clone(), &args(a), no_stdin);
        let t = run(&[
            "add",
            "prod",
            "--aws",
            "--host",
            "master.prod-cache-x.use1.cache.amazonaws.com",
            "--user",
            "app",
            "--iam",
            "--cache",
            "prod-cache",
        ])
        .unwrap();
        // `--cache` names the entry (the cache the token is signed for).
        assert!(
            t.contains("`prod-cache=master.prod-cache-x.use1.cache.amazonaws.com` in profile `local`'s ELASTICACHE_CACHES ([aws], prod-cache IAM auth)"),
            "{t}"
        );
        let store = ConnStore::new(kv.clone());
        assert!(store.get("prod").unwrap().is_none());
        let t = run(&[
            "add",
            "url",
            "rediss://app@cache-9.x:6379",
            "--iam",
            "--cache",
            "c9",
        ])
        .unwrap();
        assert!(t.contains("`c9=cache-9.x`") && t.contains("[aws]"), "{t}");
        let t = run(&["list"]).unwrap();
        assert!(t.contains("prod-cache  aws "), "{t}");
        assert!(t.contains("c9          aws     cache-9.x:6379"), "{t}");
        // Another --user than the profile's VALKEY_USER: not kept, said.
        let t = run(&[
            "add",
            "old",
            "--aws",
            "--host",
            "cache-2.x",
            "--user",
            "u",
            "--iam",
        ])
        .unwrap();
        assert!(
            t.ends_with("(VALKEY_USER stays app; --user u not kept)\n"),
            "{t}"
        );
        assert!(
            run(&["list"])
                .unwrap()
                .contains("old         aws     cache-2.x:6379")
        );
        for bad in [
            &["add", "z", "--aws", "--host", "h", "--cache", "c"][..],
            &["add", "z", "--manual", "--host", "h", "--cache", "c"][..],
            &[
                "add", "z", "--aws", "--host", "h", "--user", "u", "--iam", "--cache",
            ][..],
            &[
                "add", "z", "--aws", "--host", "h", "--user", "u", "--iam", "--cache", "a b",
            ][..],
        ] {
            assert!(run(bad).is_err(), "{bad:?}");
        }
        let e = run(&["add", "z", "--aws", "--host", "h", "--cache", "c"]).unwrap_err();
        assert!(e.to_string().contains("--cache is for --aws --iam"), "{e}");
        assert!(store.get("z").unwrap().is_none());

        // The scoped check.
        save(
            &kv,
            "scoped",
            &[
                ("AWS_REGION", "us-east-1"),
                ("AWS_ACCESS_KEY_ID", "AKIACHECK"),
                ("AWS_SECRET_ACCESS_KEY", "check-secret-never-printed"),
                ("S3_BUCKETS", "s3://logs/"),
                ("DYNAMODB_TABLES", "users,orders"),
            ],
        );
        let mocks = Mocks::sample();
        let (text, code) = check_text(kv.clone(), Some("scoped"), &mocks.backends(), &rt).unwrap();
        assert_eq!(code, 0, "{text}");
        assert!(
            text.contains(
                "s3           ok    ListObjectsV2 s3://logs (S3_BUCKETS, first of 1): 1 key"
            ),
            "{text}"
        );
        assert!(
            text.contains("dynamodb     ok    DescribeTable users (DYNAMODB_TABLES, first of 2): ACTIVE, 3 items"),
            "{text}"
        );
        assert!(
            !mocks
                .s3
                .calls
                .lock()
                .unwrap()
                .contains(&"ListBuckets".to_string())
        );
        assert!(
            !mocks
                .ddb
                .calls
                .lock()
                .unwrap()
                .contains(&"ListTables".to_string())
        );
        assert!(!text.contains("check-secret"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
