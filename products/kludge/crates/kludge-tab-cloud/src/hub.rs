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
//! - the once-per-process flag of the Valkey connections' upkeep
//!   ([`ValkeyOnce`], in `Backends::once`): the conversion of the old
//!   typed `[aws]` rows and the clearing of the obsolete
//!   `cloud/valkey_aws` table (the removed ElastiCache discovery's).
//!
//! What a session chooses stays in its tab: the active profile (which
//! entry / cred it uses), cursors, filters, forms, the open view. Nothing
//! here holds view state. Locks: std mutexes are taken with
//! `unwrap_or_else(|e| e.into_inner())` and never held across an await
//! (the pool's per-entry async mutexes are what a network call holds).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kludge_storage::KvStore;

use crate::Backends;
use crate::auth::{self, CloudEnv, CredCache, CredStore};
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
    /// `ListTables` (or the tables the profile names) and whether
    /// configured.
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

    /// Drop the listings past [`LIST_TTL`] (the server's sweep; `get`
    /// and `put` drop them too, but only when asked). How many went.
    pub fn sweep(&self) -> usize {
        self.sweep_at(Instant::now())
    }

    /// [`ListCache::sweep`] as of `now` (tests).
    pub fn sweep_at(&self, now: Instant) -> usize {
        let mut m = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let before = m.len();
        m.retain(|_, (at, _)| now.saturating_duration_since(*at) < LIST_TTL);
        before - m.len()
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

/// Once per process, whoever asks first (the first connection read of
/// any session): the typed `[aws]` rows' conversion (the store's marker
/// keeps that to once ever) and the clearing of the obsolete
/// `cloud/valkey_aws` rows.
#[derive(Default)]
pub struct ValkeyOnce {
    taken: AtomicBool,
}

impl ValkeyOnce {
    /// `true` the first time it is asked in this process.
    pub fn take(&self) -> bool {
        !self.taken.swap(true, Ordering::AcqRel)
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
            once: Arc::default(),
            lambda: Arc::new(crate::lambda::RealLambda),
        };
        Arc::new(Self {
            creds: Arc::new(CredCache::new().with_store(CredStore::new(kv))),
            backends,
            valkey: Some(pool),
        })
    }

    /// The memory rule's sweep (every few minutes, from the server's
    /// [`kludge_idle::Sweeper`]): expired or day-unused credentials,
    /// expired Vault tokens, stale listings, Valkey connections idle past
    /// [`crate::valkey::POOL_IDLE`]. Nothing here is the user's content:
    /// each comes back on next use (the store, a login, a new listing, a
    /// new connection). How many items went.
    pub fn sweep_expired(&self) -> usize {
        self.creds.sweep_expired()
            + self.backends.vault.sweep_expired()
            + self.backends.lists.sweep()
            + self.valkey.as_ref().map_or(0, |p| p.sweep_idle())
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

#[cfg(test)]
mod sweep_tests {
    use super::*;

    /// The memory rule: a listing past its TTL is dropped by the sweep
    /// (not only when asked again); a fresh one stays.
    #[test]
    fn the_sweep_drops_stale_listings_only() {
        let lists = ListCache::default();
        let env = CloudEnv::new("dev", vec![], vec![]);
        lists.put(&env, "eu-west-1", "s3", Listed::Tables(vec![], false));
        lists.put(
            &env,
            "eu-west-1",
            "ddb",
            Listed::Tables(vec!["t".into()], false),
        );
        assert_eq!(lists.sweep(), 0);
        assert_eq!(lists.len(), 2);
        let later = Instant::now() + LIST_TTL + Duration::from_secs(1);
        assert_eq!(lists.sweep_at(later), 2);
        assert!(lists.is_empty());
    }
}
