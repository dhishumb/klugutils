//! `CloudHub`: what every session's Cloud tab shares on one server -
//! built once (`kludge-core`'s `Services`, standalone too) and handed to
//! each `CloudTab` by `Arc`; `kludge cloud check` builds its own.
//!
//! - the credential cache ([`CredCache`], keyed by profile + inputs and
//!   checked against the stored-creds generation, so one login serves
//!   every session on the profile and a logout voids it for all);
//! - the Valkey pool ([`RealValkey`]: one entry per connection
//!   fingerprint, a list and a detail connection each, idle entries
//!   swept after [`valkey::POOL_IDLE`]);
//! - the HTTP client (the process-wide `reqwest::Client`, `aws::http_client`);
//! - the S3 bucket / DynamoDB table / Lambda function lists per (profile
//!   fingerprint, region), for [`LIST_TTL`] (`R` invalidates; the Adapt
//!   view's table discovery reads the DynamoDB one);
//! - the Vault tokens ([`crate::vault::VaultHub`], in `Backends::vault`):
//!   one login per (profile fingerprint, address, mount, role), held to
//!   `lease - 60 s`, renewed or logged in again - memory only;
//! - the ElastiCache discovery ([`AwsLists`], in `Backends::aws`): the
//!   `[aws]` list per (profile, credential inputs, region), in memory and
//!   in `cloud/valkey_aws` for [`AWS_LIST_TTL`], the IAM users picked at
//!   the prompt (memory only), and the once-per-process conversion of
//!   the old typed `[aws]` rows.
//!
//! What a session chooses stays in its tab: the active profile (which
//! entry / cred it uses), cursors, filters, forms, the open view. Nothing
//! here holds view state. Locks: std mutexes are taken with
//! `unwrap_or_else(|e| e.into_inner())` and never held across an await
//! (the pool's per-entry async mutexes are what a network call holds).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use kludge_storage::{CLOUD_VALKEY_AWS_TABLE, KvHandle, KvStore};
use serde_json::{Value, json};

use crate::Backends;
use crate::auth::{self, CloudEnv, CredCache, CredStore};
use crate::elasticache::{AwsCache, CacheUser};
use crate::s3::Bucket;
use crate::valkey::{self, RealValkey};

/// How long a listed set of buckets / tables / functions is reused.
pub const LIST_TTL: Duration = Duration::from_secs(60);

/// A cached listing.
#[derive(Clone, Debug, PartialEq)]
pub enum Listed {
    /// `ListBuckets` (or the configured / prefixed names) and whether the
    /// profile named them.
    Buckets(Vec<Bucket>, bool),
    /// `ListTables` (or `DYNAMODB_TABLES`) and whether configured.
    Tables(Vec<String>, bool),
    /// `ListFunctions` (or `LAMBDA_FUNCTIONS`) and whether configured.
    Functions(Vec<crate::lambda::FunctionSummary>, bool),
}

/// The bucket / table lists by `(profile fingerprint, region, service)`.
#[derive(Default)]
pub struct ListCache {
    entries: Mutex<HashMap<ListKey, (Instant, Listed)>>,
}

/// `(profile print, region, service)`.
type ListKey = (String, String, &'static str);

/// The fingerprint a list is cached under: the profile's keys this tab
/// reads (credentials' inputs included; values hashed, never kept).
pub fn profile_print(env: &CloudEnv) -> String {
    format!("{}|{}", env.profile, env.fingerprint(auth::PROFILE_KEYS))
}

impl ListCache {
    /// A fresh listing of `service` for `env` in `region`, if one is held.
    pub fn get(&self, env: &CloudEnv, region: &str, service: &'static str) -> Option<Listed> {
        let key = (profile_print(env), region.to_string(), service);
        let mut m = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        match m.get(&key) {
            Some((at, l)) if at.elapsed() < LIST_TTL => Some(l.clone()),
            Some(_) => {
                m.remove(&key);
                None
            }
            None => None,
        }
    }

    /// Keep `listed` for `env` in `region`.
    pub fn put(&self, env: &CloudEnv, region: &str, service: &'static str, listed: Listed) {
        let key = (profile_print(env), region.to_string(), service);
        let mut m = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        m.retain(|_, (at, _)| at.elapsed() < LIST_TTL);
        m.insert(key, (Instant::now(), listed));
    }

    /// Forget every listing of `env`'s profile (`R`).
    pub fn invalidate(&self, env: &CloudEnv) {
        let p = profile_print(env);
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(k, _, _), _| *k != p);
    }

    /// Listings held (tests).
    pub fn len(&self) -> usize {
        self.entries.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Nothing held.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// How long a discovered `[aws]` list is used without asking again (it is
/// still shown past that, with its age, when a refresh fails).
pub const AWS_LIST_TTL: Duration = Duration::from_secs(24 * 3600);

/// A discovered `[aws]` list: when, the caches and the users.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AwsListed {
    pub at: SystemTime,
    pub caches: Vec<AwsCache>,
    pub users: Vec<CacheUser>,
}

impl AwsListed {
    /// How old it is at `now`.
    pub fn age(&self, now: SystemTime) -> Duration {
        now.duration_since(self.at).unwrap_or_default()
    }

    /// Older than [`AWS_LIST_TTL`] at `now`.
    pub fn stale(&self, now: SystemTime) -> bool {
        self.age(now) >= AWS_LIST_TTL
    }

    /// The `cloud/valkey_aws` row (`v: 1`).
    pub fn to_json(&self) -> Value {
        json!({
            "v": 1,
            "at": self.at.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
            "caches": self.caches.iter().map(AwsCache::to_json).collect::<Vec<_>>(),
            "users": self.users.iter().map(CacheUser::to_json).collect::<Vec<_>>(),
        })
    }

    /// Parse a row (`None`: not one).
    pub fn from_json(v: &Value) -> Option<Self> {
        let list = |k: &str| {
            v.get(k)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        };
        Some(Self {
            at: UNIX_EPOCH + Duration::from_secs(v.get("at")?.as_u64()?),
            caches: list("caches")
                .iter()
                .filter_map(AwsCache::from_json)
                .collect(),
            users: list("users")
                .iter()
                .filter_map(CacheUser::from_json)
                .collect(),
        })
    }
}

/// The ElastiCache discovery every session shares: the lists by key
/// ([`AwsLists::key`]) in memory, backed by `cloud/valkey_aws` when made
/// over a store; the IAM users picked at the prompt (memory only, by
/// profile + endpoint); and whether this process converted the typed
/// `[aws]` rows yet. The store methods are sync (blocking file I/O):
/// call them from a std thread, never the session loop or a task.
#[derive(Default)]
pub struct AwsLists {
    kv: Option<KvHandle>,
    lists: Mutex<HashMap<String, AwsListed>>,
    picks: Mutex<HashMap<String, String>>,
    generation: AtomicU64,
    converted: AtomicBool,
}

impl AwsLists {
    /// Over `kv` (`cloud/valkey_aws`).
    pub fn with_store(kv: KvHandle) -> Self {
        Self {
            kv: Some(kv),
            ..Self::default()
        }
    }

    /// A list's key: `list|<profile>|<hash of the credential inputs and
    /// the endpoint override>|<region>` (no value of a key is in it).
    pub fn key(profile: &str, print: &str, endpoint: &str, region: &str) -> String {
        let h = crate::auth::sigv4::sha256_hex(format!("{print}|{endpoint}").as_bytes());
        format!("list|{profile}|{}|{region}", &h[..16])
    }

    /// The list held in memory for `key` (no I/O).
    pub fn peek(&self, key: &str) -> Option<AwsListed> {
        self.lists
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .cloned()
    }

    /// The list for `key`: memory, else the store (then kept in memory).
    pub fn load(&self, key: &str) -> Result<Option<AwsListed>, String> {
        if let Some(l) = self.peek(key) {
            return Ok(Some(l));
        }
        let Some(kv) = &self.kv else { return Ok(None) };
        let Some(bytes) = kv.get(CLOUD_VALKEY_AWS_TABLE, key.as_bytes())? else {
            return Ok(None);
        };
        let listed = serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|v| AwsListed::from_json(&v));
        if let Some(l) = &listed {
            self.lists
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .entry(key.to_string())
                .or_insert_with(|| l.clone());
        }
        Ok(listed)
    }

    /// Keep `listed` for `key` in memory (every session sees it on its
    /// next poll: [`AwsLists::generation`] moves).
    pub fn put(&self, key: &str, listed: AwsListed) {
        self.lists
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key.to_string(), listed);
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    /// Write `listed` to the store (a no-op without one).
    pub fn persist(&self, key: &str, listed: &AwsListed) -> Result<(), String> {
        match &self.kv {
            Some(kv) => kv.put(
                CLOUD_VALKEY_AWS_TABLE,
                key.as_bytes(),
                listed.to_json().to_string().as_bytes(),
            ),
            None => Ok(()),
        }
    }

    /// Bumped by every [`AwsLists::put`] and pick.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// The IAM user picked for `endpoint` under `profile`.
    pub fn pick(&self, profile: &str, endpoint: &str) -> Option<String> {
        self.picks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&format!("{profile}|{endpoint}"))
            .cloned()
    }

    /// Remember `user` for `endpoint` under `profile` (this process only).
    pub fn set_pick(&self, profile: &str, endpoint: &str, user: &str) {
        self.picks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(format!("{profile}|{endpoint}"), user.to_string());
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    /// `true` the first time it is asked in this process (whoever gets
    /// it runs the typed-row conversion; the store's marker keeps it to
    /// once ever).
    pub fn take_conversion(&self) -> bool {
        !self.converted.swap(true, Ordering::AcqRel)
    }
}

/// The server-wide Cloud state every session's tab shares.
pub struct CloudHub {
    creds: Arc<CredCache>,
    backends: Backends,
    /// The real Valkey pool when `backends.kv` is one (status, tests).
    valkey: Option<Arc<RealValkey>>,
}

impl CloudHub {
    /// The real clients over the shared store: the credential cache
    /// backed by `cloud/creds`, the Valkey pool, the S3 / DynamoDB
    /// clients, the list cache. Does no I/O and starts no thread.
    pub fn new(kv: Arc<dyn KvStore>) -> Arc<Self> {
        let pool = Arc::new(RealValkey::default());
        let backends = Backends {
            kv: pool.clone(),
            s3: Arc::new(crate::s3::RealS3),
            ddb: Arc::new(crate::dynamo::RealDynamo),
            lists: Arc::new(ListCache::default()),
            vault: Arc::default(),
            ec: Arc::new(crate::elasticache::RealElastiCache),
            aws: Arc::new(AwsLists::with_store(kv.clone())),
            lambda: Arc::new(crate::lambda::RealLambda),
        };
        Arc::new(Self {
            creds: Arc::new(CredCache::new().with_store(CredStore::new(kv))),
            backends,
            valkey: Some(pool),
        })
    }

    /// Over explicit parts (tests: mocks, a fake Valkey pool, a cache
    /// with its own clock / generation).
    pub fn with_parts(creds: Arc<CredCache>, backends: Backends) -> Arc<Self> {
        Arc::new(Self {
            creds,
            backends,
            valkey: None,
        })
    }

    /// [`CloudHub::with_parts`] whose Valkey client is `pool` (so tests
    /// can count its connections).
    pub fn with_pool(
        creds: Arc<CredCache>,
        mut backends: Backends,
        pool: Arc<RealValkey>,
    ) -> Arc<Self> {
        backends.kv = pool.clone();
        Arc::new(Self {
            creds,
            backends,
            valkey: Some(pool),
        })
    }

    /// The shared credential cache.
    pub fn creds(&self) -> Arc<CredCache> {
        self.creds.clone()
    }

    /// The shared clients (and list cache).
    pub fn backends(&self) -> Backends {
        self.backends.clone()
    }

    /// The shared Vault token cache (and its HTTP client).
    pub fn vault(&self) -> Arc<crate::vault::VaultHub> {
        self.backends.vault.clone()
    }

    /// The shared Valkey pool, when real.
    pub fn valkey(&self) -> Option<&RealValkey> {
        self.valkey.as_deref()
    }

    /// The process-wide HTTP client S3 / DynamoDB calls use (built on
    /// first use; a clone shares its connection pool).
    pub fn http(&self) -> crate::aws::CloudResult<reqwest::Client> {
        crate::aws::http_client()
    }

    /// The pool's idle timeout (status lines, docs).
    pub fn pool_idle(&self) -> Duration {
        valkey::POOL_IDLE
    }
}
