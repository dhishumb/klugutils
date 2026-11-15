//! [`kludge_tab_api::ValkeyReader`] over the Cloud tab's shared state: the
//! HTTP tab's providers list (`[http.providers]`) reads its keys and
//! schemas through it, so the HTTP crate never depends on the Cloud crate.
//!
//! A `conn` is resolved on every call, over the session's active profile
//! (`set_profile`, the HTTP tab's app profile): a `redis://` / `rediss://`
//! URL through `ValkeyConn::from_url` (manual), else an alias - a stored
//! `cloud/valkey` connection, `profile` (the profile's own `VALKEY_*`), or
//! an `[aws]` cache of the profile (`ELASTICACHE_CACHES`, `aws:<name>` or
//! the bare name). An IAM target takes the profile's credentials from the
//! hub's `CredCache` (a login when none is held, as `kludge cloud check`
//! does). The commands run on the hub's clients (`Backends::kv`: the pool
//! in the server, a mock in tests) on the shared runtime; the answer goes
//! back on the reply channel. Errors are one line, `valkey <conn>: <why>`,
//! with a URL's password masked.

use std::sync::{Arc, Mutex, mpsc};

use kludge_storage::{EnvStore, KvStore};
use kludge_tab_api::SessionCtx;
use kludge_tab_api::valkey::{Reply, SCAN_CAP, ValkeyReader};
use kludge_tab_cloud::auth::{self, CloudEnv};
use kludge_tab_cloud::aws::Access;
use kludge_tab_cloud::check;
use kludge_tab_cloud::connections::{self, ConnAuth, ConnStore, ValkeyConn};
use kludge_tab_cloud::elasticache;
use kludge_tab_cloud::hub::CloudHub;
use kludge_tab_cloud::valkey;

/// Keys asked per `SCAN` page.
const SCAN_COUNT: u32 = 1000;

/// The Cloud hub's Valkey, read-only, for one session.
pub(crate) struct CloudValkeyReader {
    hub: Arc<CloudHub>,
    kv: Arc<dyn KvStore>,
    rt: tokio::runtime::Handle,
    ctx: SessionCtx,
    profile: Mutex<String>,
}

impl CloudValkeyReader {
    /// A reader for the session `ctx` over the shared `hub` and store.
    pub(crate) fn new(
        hub: Arc<CloudHub>,
        kv: Arc<dyn KvStore>,
        rt: tokio::runtime::Handle,
        ctx: SessionCtx,
    ) -> Self {
        Self {
            hub,
            kv,
            rt,
            ctx,
            profile: Mutex::new(kludge_storage::DEFAULT_PROFILES[0].to_string()),
        }
    }

    /// Run `op` against `conn`'s target on the runtime; its answer (or the
    /// resolution's error, prefixed) goes back on the reply.
    fn run<T, F>(&self, conn: &str, op: F) -> Reply<T>
    where
        T: Send + 'static,
        F: FnOnce(Arc<dyn valkey::KvBrowser>, Access) -> Fut<Result<T, String>> + Send + 'static,
    {
        let (tx, rx) = mpsc::channel();
        let hub = self.hub.clone();
        let kv = self.kv.clone();
        let cwd = self.ctx.cwd_buf();
        let profile = self
            .profile
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let conn = conn.trim().to_string();
        self.rt.spawn(async move {
            let label = shown(&conn);
            let r = match valkey_access(&hub, kv, profile, conn, &cwd).await {
                Err(e) => Err(e),
                Ok(a) => op(hub.backends().kv, a).await,
            };
            let _ = tx.send(r.map_err(|e| format!("valkey {label}: {e}")));
        });
        rx
    }
}

/// The access for connection `conn` (a URL, a stored alias, `profile`, an
/// `[aws]` cache) over `profile`: the one resolver every Valkey read from
/// outside the Cloud tab goes through (the HTTP tab's providers, `kl cloud
/// valkey keys / get`). Store reads on a blocking task; an IAM target's
/// credentials from the hub's `CredCache`. The error is unprefixed (callers
/// name the connection with [`shown`]).
pub(crate) async fn valkey_access(
    hub: &CloudHub,
    kv: Arc<dyn KvStore>,
    profile: String,
    conn: String,
    cwd: &std::path::Path,
) -> Result<Access, String> {
    let (env, venv) = tokio::task::spawn_blocking(move || resolve_env(kv, &profile, &conn))
        .await
        .map_err(|e| e.to_string())??;
    access_for(hub, env, venv, cwd).await
}

/// The connection `kl cloud valkey keys / get` reads without `--conn`:
/// `[http.providers] valkey` (what the providers list reads), else
/// `profile` (the profile's own `VALKEY_*`).
pub(crate) fn default_conn(providers_valkey: &str) -> String {
    match providers_valkey.trim() {
        "" => connections::PROFILE_CONN.to_string(),
        c => c.to_string(),
    }
}

/// A boxed, sendable future (the cloud crate's `BoxFut` shape, owned).
type Fut<T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send>>;

/// `conn` as an error may name it: a URL with its password masked.
pub(crate) fn shown(conn: &str) -> String {
    if is_url(conn) {
        connections::mask_url(conn)
    } else {
        conn.to_string()
    }
}

fn is_url(conn: &str) -> bool {
    let c = conn.to_ascii_lowercase();
    c.starts_with("redis://") || c.starts_with("rediss://")
}

/// The active profile's env (backed by `shared`) and the env of
/// connection `conn` over it. Store reads only.
fn resolve_env(
    kv: Arc<dyn KvStore>,
    profile: &str,
    conn: &str,
) -> Result<(CloudEnv, CloudEnv), String> {
    let env = match profile_env(&kv, profile)? {
        Some(env) => env,
        None => CloudEnv::new(profile, Vec::new(), Vec::new()).with_shared(
            EnvStore::new(kv.clone())
                .load(kludge_storage::SHARED_PROFILE)?
                .as_ref(),
        ),
    };
    let conns = if is_url(conn) {
        Vec::new()
    } else {
        ConnStore::new(kv).list()?
    };
    let venv = resolve_conn(&env, &conns, conn)?;
    Ok((env, venv))
}

/// Profile `profile`'s cloud env, backed by `shared`; `None` when there is
/// no such profile. Store reads only.
pub(crate) fn profile_env(
    kv: &Arc<dyn KvStore>,
    profile: &str,
) -> Result<Option<CloudEnv>, String> {
    let store = EnvStore::new(kv.clone());
    let Some(p) = store.load(profile)? else {
        return Ok(None);
    };
    let shared = store.load(kludge_storage::SHARED_PROFILE)?;
    Ok(Some(CloudEnv::from_profile(&p).with_shared(shared.as_ref())))
}

/// The env connection `conn` (a URL, a stored alias, `profile`, or an
/// `[aws]` cache) connects with over `env`.
pub(crate) fn resolve_conn(
    env: &CloudEnv,
    conns: &[ValkeyConn],
    conn: &str,
) -> Result<CloudEnv, String> {
    let c = conn.trim();
    if c.is_empty() {
        return Err("no connection named ([http.providers] valkey)".into());
    }
    if is_url(c) {
        return ValkeyConn::from_url("providers", c, ConnAuth::Manual)?.apply(env);
    }
    let name = c.to_ascii_lowercase();
    let (own, shared) = elasticache::profile_caches(env);
    let rows = elasticache::merge(&own, &shared);
    // The `[aws]` caches by the name a user types (no `aws:` prefix).
    let caches: Vec<&str> = rows
        .iter()
        .map(|r| r.id.strip_prefix(elasticache::AWS_ID).unwrap_or(&r.id))
        .collect();
    // `profile` is the profile's own VALKEY_URL / VALKEY_HOST, not the
    // Cloud tab's current connection: say so before anything connects.
    if name == connections::PROFILE_CONN
        && env.get("VALKEY_URL").is_none()
        && env.get("VALKEY_HOST").is_none()
    {
        return Err(format!(
            "the profile sets no VALKEY_URL / VALKEY_HOST; its [aws] caches are: {} - name one of those in [http.providers] valkey",
            or_none(&caches)
        ));
    }
    if let Some(r) = connections::resolve(env, conns, &name) {
        return r;
    }
    let id = if elasticache::is_aws_id(&name) {
        name.clone()
    } else {
        format!("{}{name}", elasticache::AWS_ID)
    };
    match rows.iter().find(|r| r.id == id) {
        Some(row) => check::aws_env(env, row),
        None => {
            let known: Vec<&str> = conns
                .iter()
                .map(|c| c.name.as_str())
                .chain(caches.iter().copied())
                .collect();
            Err(format!(
                "no Valkey connection `{c}` in profile {} (the Cloud tab's Valkey view lists them); the connections are: {}",
                env.profile,
                or_none(&known)
            ))
        }
    }
}

/// `names` joined for an error, or what to add when there are none.
fn or_none(names: &[&str]) -> String {
    if names.is_empty() {
        "none - add one to ELASTICACHE_CACHES or a [manual] connection in the Cloud tab".into()
    } else {
        names.join(", ")
    }
}

/// The access for `venv`: the profile's credentials when the target signs
/// an IAM token, none otherwise.
async fn access_for(
    hub: &CloudHub,
    env: CloudEnv,
    venv: CloudEnv,
    cwd: &std::path::Path,
) -> Result<Access, String> {
    let target = valkey::target_from_env(&venv)?;
    let creds = if target.iam.is_some() {
        let src = auth::source_in(&env, cwd)
            .ok_or("IAM auth needs AWS credentials, and the profile has none")?;
        Some(
            hub.creds()
                .get(&env, &*src)
                .await
                .map_err(|e| e.to_string())?,
        )
    } else {
        None
    };
    Ok(Access { env: venv, creds })
}

impl ValkeyReader for CloudValkeyReader {
    fn scan(&self, conn: &str, pattern: &str) -> Reply<Vec<String>> {
        let pattern = pattern.to_string();
        self.run(conn, move |kv, a| {
            Box::pin(async move {
                let mut keys = std::collections::BTreeSet::new();
                let mut cursor = valkey::ScanCursor::START;
                loop {
                    let page = kv.scan(&a, cursor, &pattern, SCAN_COUNT).await?;
                    keys.extend(page.keys);
                    cursor = page.cursor;
                    if !cursor.more() || keys.len() >= SCAN_CAP {
                        break;
                    }
                }
                Ok(keys.into_iter().take(SCAN_CAP).collect())
            })
        })
    }

    fn read(&self, conn: &str, key: &str, field: Option<&str>) -> Reply<Option<String>> {
        let (key, field) = (key.to_string(), field.map(str::to_string));
        self.run(conn, move |kv, a| {
            Box::pin(async move {
                let v = match &field {
                    Some(f) => kv.hget(&a, &key, f).await?,
                    None => kv.get(&a, &key).await?,
                };
                Ok(v.map(|b| String::from_utf8_lossy(&b).into_owned()))
            })
        })
    }

    fn key_type(&self, conn: &str, key: &str) -> Reply<String> {
        let key = key.to_string();
        self.run(conn, move |kv, a| {
            Box::pin(async move { kv.key_type(&a, &key).await })
        })
    }

    fn set_profile(&self, profile: &str) {
        *self.profile.lock().unwrap_or_else(|e| e.into_inner()) = profile.to_string();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use kludge_storage::Section;
    use kludge_tab_cloud::auth::CredCache;
    use kludge_tab_cloud::mock::{MockKv, MockValue, Mocks};

    use super::*;

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
    }

    /// A store with profile `dev` and a stored manual connection `cache1`;
    /// a reader over a hub whose Valkey is a `MockKv` holding `keys`.
    fn reader(rt: &tokio::runtime::Runtime) -> (CloudValkeyReader, Arc<MockKv>) {
        let kv: Arc<dyn KvStore> = kludge_tab_cloud::mock::MemStore::handle();
        let store = EnvStore::new(kv.clone());
        store.seed_defaults().unwrap();
        let mut dev = store.load("dev").unwrap().unwrap();
        dev.set(Section::Env, "VALKEY_TIMEOUT_MS", "1000");
        store.save(&dev).unwrap();
        let c = ValkeyConn::new("cache1", ConnAuth::Manual, "cache-1.local")
            .checked()
            .unwrap();
        ConnStore::new(kv.clone()).save(&c).unwrap();
        let mut keys = BTreeMap::new();
        for k in [
            "adaptv2:dev:RepAvailability",
            "adaptv2:dev:AddressValidation:schema.json",
            "adaptv2:qa:Other",
        ] {
            keys.insert(k.to_string(), (MockValue::Str("{}".into()), -1));
        }
        let mocks = Mocks {
            kv: Arc::new(MockKv {
                keys,
                ..MockKv::default()
            }),
            ..Mocks::sample()
        };
        let hub = CloudHub::with_parts(Arc::new(CredCache::new()), mocks.backends());
        let r = CloudValkeyReader::new(hub, kv, rt.handle().clone(), SessionCtx::default());
        r.set_profile("dev");
        (r, mocks.kv)
    }

    fn wait<T>(rx: Reply<T>) -> Result<T, String> {
        rx.recv_timeout(std::time::Duration::from_secs(60))
            .expect("an answer")
    }

    /// An alias resolves through the stored connections and SCANs on its
    /// target; a URL resolves; an unknown alias is an error naming it.
    #[test]
    fn an_alias_or_a_url_resolves_and_an_unknown_alias_is_named() {
        let rt = rt();
        let (r, mock) = reader(&rt);
        let keys = wait(r.scan("cache1", "adaptv2:dev:*")).unwrap();
        assert_eq!(
            keys,
            vec![
                "adaptv2:dev:AddressValidation:schema.json",
                "adaptv2:dev:RepAvailability"
            ]
        );
        let targets = mock.targets.lock().unwrap().clone();
        assert!(
            targets
                .iter()
                .all(|t| t.starts_with("redis://cache-1.local:6379")),
            "{targets:?}"
        );
        assert!(mock.calls.lock().unwrap()[0].ends_with("adaptv2:dev:*"));

        // Any case: aliases are stored lowercase.
        assert_eq!(
            wait(r.key_type("CACHE1", "adaptv2:qa:Other")).unwrap(),
            "string"
        );
        assert_eq!(
            wait(r.read("cache1", "adaptv2:qa:Other", None))
                .unwrap()
                .as_deref(),
            Some("{}")
        );

        let n = mock.targets.lock().unwrap().len();
        let keys = wait(r.scan("redis://u:sekret@10.0.0.9:6390", "adaptv2:qa:*")).unwrap();
        assert_eq!(keys, vec!["adaptv2:qa:Other"]);
        let t = mock.targets.lock().unwrap()[n..].to_vec();
        assert!(t.iter().all(|t| t.contains("10.0.0.9:6390")), "{t:?}");

        let e = wait(r.scan("nope", "*")).unwrap_err();
        assert!(
            e.starts_with("valkey nope: no Valkey connection `nope`"),
            "{e}"
        );
        let e = wait(r.scan("redis://u:sekret@", "*")).unwrap_err();
        assert!(!e.contains("sekret"), "never the password: {e}");
    }

    /// `profile` with no VALKEY_URL / VALKEY_HOST in the profile names the
    /// `[aws]` caches it could use instead, before anything connects; an
    /// unknown alias lists the stored connections and the caches.
    #[test]
    fn the_profile_alias_without_keys_names_the_aws_caches() {
        let rt = rt();
        let (r, mock) = reader(&rt);
        let e = wait(r.scan("profile", "*")).unwrap_err();
        assert_eq!(
            e,
            "valkey profile: the profile sets no VALKEY_URL / VALKEY_HOST; its [aws] caches are: none - add one to ELASTICACHE_CACHES or a [manual] connection in the Cloud tab - name one of those in [http.providers] valkey"
        );
        // Two caches in `shared` (the Cloud tab's `[aws]` rows).
        let store = EnvStore::new(r.kv.clone());
        let mut shared = store
            .load(kludge_storage::SHARED_PROFILE)
            .unwrap()
            .unwrap_or_else(|| kludge_storage::EnvProfile::new(kludge_storage::SHARED_PROFILE));
        shared.set(
            Section::Env,
            elasticache::PROFILE_KEY,
            "orders=orders-abc.serverless.use1.cache.amazonaws.com,clustercfg.carts.x1.use1.cache.amazonaws.com:6380",
        );
        store.save(&shared).unwrap();
        let e = wait(r.scan("profile", "*")).unwrap_err();
        assert_eq!(
            e,
            "valkey profile: the profile sets no VALKEY_URL / VALKEY_HOST; its [aws] caches are: orders, carts - name one of those in [http.providers] valkey"
        );
        assert!(mock.targets.lock().unwrap().is_empty(), "nothing connected");
        let e = wait(r.scan("nope", "*")).unwrap_err();
        assert!(
            e.starts_with("valkey nope: no Valkey connection `nope`")
                && e.ends_with("; the connections are: cache1, orders, carts"),
            "{e}"
        );

        // A profile that sets VALKEY_URL: `profile` is that.
        let mut dev = store.load("dev").unwrap().unwrap();
        dev.set(Section::Env, "VALKEY_URL", "redis://own.local:6379");
        store.save(&dev).unwrap();
        wait(r.scan("profile", "adaptv2:qa:*")).unwrap();
        let t = mock.targets.lock().unwrap().clone();
        assert!(t.iter().all(|t| t.contains("own.local")), "{t:?}");
    }

    /// The providers reader goes through the cluster routing: a provider
    /// key on the second shard reads there (node 1 never asked), and the
    /// listing holds every primary's keys.
    #[test]
    fn a_provider_key_on_another_shard_is_read_there() {
        use crate::cloud_cmd::quick::tests::{mini_cluster, mini_owner};
        let rt = rt();
        let names: Vec<String> = (0..20).map(|i| format!("adaptv2:dev:P{i:02}")).collect();
        let c = mini_cluster(rt.handle(), &names, None);
        let kv: Arc<dyn KvStore> = kludge_tab_cloud::mock::MemStore::handle();
        EnvStore::new(kv.clone()).seed_defaults().unwrap();
        let b = kludge_tab_cloud::Backends {
            kv: Arc::new(kludge_tab_cloud::valkey::RealValkey::default()),
            ..Mocks::sample().backends()
        };
        let hub = CloudHub::with_parts(Arc::new(CredCache::new()), b);
        let r = CloudValkeyReader::new(hub, kv, rt.handle().clone(), SessionCtx::default());
        r.set_profile("dev");
        let url = format!("redis://127.0.0.1:{}", c.seed);
        let keys = wait(r.scan(&url, "adaptv2:dev:*")).unwrap();
        assert_eq!(keys, names);
        let k2 = names.iter().find(|k| mini_owner(k) == 2).unwrap();
        let v = wait(r.read(&url, k2, None)).unwrap();
        assert_eq!(v.as_deref(), Some(format!("v:{k2}").as_str()));
        assert_eq!(wait(r.key_type(&url, k2)).unwrap(), "string");
        assert!(!c.log(1).iter().any(|l| l.ends_with(&format!(" {k2}"))));
        assert!(c.log(2).contains(&format!("GET {k2}")));
    }
}
