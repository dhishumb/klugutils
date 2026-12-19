//! OAuth 2.0 tokens on send: refreshed on the worker before the request
//! when they are about to expire.
//!
//! A send whose auth is OAuth 2.0 checks the token first ([`needs_token`]:
//! no access token, or `expires_at - 30 s` has passed). Then, on the send
//! worker, before the request:
//!
//! - a refresh token -> the `refresh_token` grant (if that fails, a
//!   client-credentials / password config runs its own grant instead);
//! - no refresh token -> client credentials / password re-run their
//!   grant; a refresh-token config can't; authorization code still asks
//!   (`g` then `f`) and the request goes with the old token.
//!
//! One refresh is in flight per auth config ([`ensure_fresh`] holds a
//! per-config async lock, keyed by [`manual_cache_key`], the cache's
//! key): a second send that arrives meanwhile waits and takes the token
//! the first one got. The new tokens come back with the response
//! (`SendMsg::Done::oauth`) and land on the auth they came from - the
//! request's, or the folder's / collection's it inherits.
//!
//! **Tokens are per user** ([`own_tokens`]): the tokens a request carries
//! were fetched for one resolved config (`OAuth2State::token_key`, its
//! [`manual_cache_key`]); under a profile that resolves another user (or
//! client, secret, scope...) they are not this send's and are ignored -
//! the shared cache by this config's key, else a fetch.
//!
//! **Token presets** (`kludge-oauth`): a request whose `Auth::preset`
//! names one gets `Authorization: Bearer <token>` from [`preset_token`]
//! instead of its own auth. The preset is resolved against the session's
//! merged HTTP profile on the UI thread (`HttpTab::job_for`); the token is
//! fetched here on the worker, under the same per-key lock as a refresh,
//! and cached in the shared table [`TOKENS_TABLE`] keyed by
//! `PresetConfig::cache_key`. A manual OAuth config's tokens are cached
//! there too, under [`manual_cache_key`]. Every write or delete bumps
//! [`tokens_generation`]. The token itself never leaves the worker except
//! inside the request: what comes back to the tab is a [`PresetOutcome`].
//!
//! **Expired tokens leave the store** ([`prune_expired`]): a row that is
//! no longer good is deleted, or, when it holds a refresh token, kept
//! with the access token cleared (the refresh token is the only way an
//! authorization-code config gets a new one). It runs at server start,
//! from the tab's `poll` at most once per [`PRUNE_EVERY`] per process,
//! and on use: a send that finds its cached row stale settles it before
//! fetching, so a failed fetch leaves no expired token behind.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use kludge_oauth::PresetConfig;
use kludge_storage::KvStore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{OAuth2State, OAuthGrant, OAuthMsg, apply_vars, now_secs};

/// The shared token cache: key = a preset's `cache_key()` or a manual
/// config's [`manual_cache_key`], value = a [`CachedToken`] as JSON.
pub(crate) const TOKENS_TABLE: &str = kludge_storage::HTTP_OAUTH_TOKENS_TABLE;

static TOKENS_GEN: AtomicU64 = AtomicU64::new(0);

/// Bumped on every write to [`TOKENS_TABLE`]; a session's memo of token
/// expiries is dropped when it moves.
pub(crate) fn tokens_generation() -> u64 {
    TOKENS_GEN.load(Ordering::SeqCst)
}

fn bump_tokens() {
    TOKENS_GEN.fetch_add(1, Ordering::SeqCst);
}

/// One cached token.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct CachedToken {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: String,
    /// Unix seconds; 0 = no expiry known.
    #[serde(default)]
    pub expires_at: i64,
    #[serde(default)]
    pub fetched_at: i64,
}

impl std::fmt::Debug for CachedToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CachedToken")
            .field("access_token", &kludge_oauth::MASK)
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

impl CachedToken {
    /// Not stale: an access token whose expiry (less [`EARLY_SECS`]) is
    /// ahead, or, with no expiry known, fetched under a minute ago.
    pub(crate) fn still_good(&self, now: i64) -> bool {
        !self.access_token.is_empty()
            && if self.expires_at > 0 {
                self.expires_at - EARLY_SECS > now
            } else {
                now - self.fetched_at < NO_EXPIRY_REUSE_SECS
            }
    }
}

/// The cached token under `key` (sync: call off the async workers).
pub(crate) fn cached_token(kv: &dyn KvStore, key: &str) -> Option<CachedToken> {
    let bytes = kv.get(TOKENS_TABLE, key.as_bytes()).ok().flatten()?;
    serde_json::from_slice(&bytes).ok()
}

/// Store `t` under `key` and bump the generation.
pub(crate) fn store_token(kv: &dyn KvStore, key: &str, t: &CachedToken) {
    if let Ok(bytes) = serde_json::to_vec(t) {
        let _ = kv.put(TOKENS_TABLE, key.as_bytes(), &bytes);
        bump_tokens();
    }
}

/// What [`settle_stale`] did to a stale row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Settled {
    Deleted,
    Cleared,
    /// Already cleared (a refresh token and nothing else): left alone.
    Unchanged,
}

/// The stale row `t` under `key` with its access token gone: deleted
/// without a refresh token, else rewritten holding only the refresh
/// token (`expires_at` 0, `fetched_at` kept). Does not bump the
/// generation (callers do, once).
fn settle_stale(kv: &dyn KvStore, key: &str, t: &CachedToken) -> Settled {
    if t.refresh_token.is_empty() {
        let _ = kv.delete(TOKENS_TABLE, key.as_bytes());
        return Settled::Deleted;
    }
    if t.access_token.is_empty() && t.expires_at == 0 {
        return Settled::Unchanged;
    }
    let kept = CachedToken {
        access_token: String::new(),
        refresh_token: t.refresh_token.clone(),
        expires_at: 0,
        fetched_at: t.fetched_at,
    };
    match serde_json::to_vec(&kept) {
        Ok(bytes) => {
            let _ = kv.put(TOKENS_TABLE, key.as_bytes(), &bytes);
            Settled::Cleared
        }
        Err(_) => Settled::Unchanged,
    }
}

/// The cached token under `key` when it is good; a stale one is settled
/// on the spot ([`settle_stale`], the generation bumped) and returned as
/// it was, so the caller can still use its refresh token.
fn take_cached(kv: &dyn KvStore, key: &str, now: i64) -> Option<CachedToken> {
    let t = cached_token(kv, key)?;
    if !t.still_good(now) && settle_stale(kv, key, &t) != Settled::Unchanged {
        bump_tokens();
    }
    Some(t)
}

/// How often the HTTP tab's `poll` prunes the token table (per process).
pub(crate) const PRUNE_EVERY: Duration = Duration::from_secs(300);

/// The process-wide stamp of the last periodic prune; a tab holds a
/// clone (tests give theirs a private one).
pub(crate) type PruneStamp = Arc<Mutex<Option<Instant>>>;

/// The stamp every session shares.
pub(crate) static PRUNE_STAMP: LazyLock<PruneStamp> = LazyLock::new(PruneStamp::default);

/// Is a periodic prune due at `now`? Takes the stamp when it is, so a
/// second caller inside [`PRUNE_EVERY`] gets `false`.
pub(crate) fn prune_due(stamp: &Mutex<Option<Instant>>, now: Instant) -> bool {
    let mut last = stamp.lock().unwrap_or_else(|e| e.into_inner());
    if last.is_some_and(|t| now.saturating_duration_since(t) < PRUNE_EVERY) {
        return false;
    }
    *last = Some(now);
    true
}

/// What [`prune_expired`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pruned {
    /// Stale rows with no refresh token (or unreadable): removed.
    pub deleted: usize,
    /// Stale rows with a refresh token: the access token cleared.
    pub cleared: usize,
}

impl Pruned {
    /// The server log's line, `None` when nothing changed. Counts only.
    pub fn log_line(&self) -> Option<String> {
        (self.deleted + self.cleared > 0).then(|| {
            format!(
                "oauth tokens: {} expired removed, {} kept for their refresh token",
                self.deleted, self.cleared
            )
        })
    }
}

/// Remove the expired OAuth tokens from the shared token table at `now`
/// (Unix seconds): a stale row without a refresh token is deleted, one
/// with a refresh token keeps only that; then the table is compacted
/// when anything was deleted. A row whose fetch is in flight here is
/// skipped. Sync: call it off the async workers.
pub fn prune_expired(kv: &dyn KvStore, now: i64) -> Pruned {
    let mut out = Pruned::default();
    let Ok(rows) = kv.iter(TOKENS_TABLE, 0, usize::MAX) else {
        return out;
    };
    for (k, v) in rows {
        let parsed: Option<CachedToken> = serde_json::from_slice(&v).ok();
        if parsed.as_ref().is_some_and(|t| t.still_good(now)) {
            continue;
        }
        let key = String::from_utf8_lossy(&k).into_owned();
        // A preset fetch holds its key's slot from the read to the
        // write: leave that row to it.
        let slot = IN_FLIGHT
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .cloned();
        let _held = match &slot {
            Some(s) => match s.try_lock() {
                Ok(g) => Some(g),
                Err(_) => continue,
            },
            None => None,
        };
        // Written since the scan (a fetch elsewhere): not this row any more.
        if kv.get(TOKENS_TABLE, &k).ok().flatten().as_deref() != Some(&v[..]) {
            continue;
        }
        match parsed {
            Some(t) => match settle_stale(kv, &key, &t) {
                Settled::Deleted => out.deleted += 1,
                Settled::Cleared => out.cleared += 1,
                Settled::Unchanged => {}
            },
            None => {
                let _ = kv.delete(TOKENS_TABLE, &k);
                out.deleted += 1;
            }
        }
    }
    if out.deleted + out.cleared > 0 {
        bump_tokens();
    }
    if out.deleted > 0 {
        let _ = kv.compact(TOKENS_TABLE);
    }
    out
}

/// Drop the cached tokens under `keys` (here and in the in-flight memo);
/// how many rows there were.
pub(crate) fn forget_tokens(kv: &dyn KvStore, keys: &[String]) -> usize {
    let mut n = 0;
    for k in keys {
        if kv.get(TOKENS_TABLE, k.as_bytes()).ok().flatten().is_some() {
            n += 1;
        }
        let _ = kv.delete(TOKENS_TABLE, k.as_bytes());
        IN_FLIGHT
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(k);
    }
    bump_tokens();
    n
}

/// Forget the last token a manual config's refresh got (`o`), so the
/// next send can't take it from the in-flight memo (keyed like the cache).
pub(crate) fn forget_inflight(o: &OAuth2State, vars: &BTreeMap<String, String>) {
    IN_FLIGHT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&manual_cache_key(o, vars));
}

/// Whether the tokens on `o` are this config's under `vars`: no token URL
/// (a pasted bearer), or fetched / cached under the same
/// [`manual_cache_key`] (`o.token_key`). An empty `token_key` (a request
/// an older build saved) with a token URL is not.
pub(crate) fn owns_tokens(o: &OAuth2State, vars: &BTreeMap<String, String>) -> bool {
    apply_vars(&o.token_url, vars).trim().is_empty()
        || (!o.token_key.is_empty() && o.token_key == manual_cache_key(o, vars))
}

/// A `{{KEY}}` reference and nothing else: resolved per profile, so never
/// another user's token.
fn is_var_ref(t: &str) -> bool {
    let t = t.trim();
    t.len() > 4 && t.starts_with("{{") && t.ends_with("}}") && !t[2..t.len() - 2].contains("}}")
}

/// `o` with the tokens that are not this config's under `vars` dropped
/// ([`owns_tokens`]): the access token (unless it is a `{{KEY}}`
/// reference) with its expiry, and the refresh token - except the
/// refresh-token grant's (the grant's input) and an older build's
/// authorization-code one (no `token_key` yet: its key names no user, the
/// identity is the browser login, and it is the only way to a new token
/// without authorizing again). What a send, `yc`, the code exports, the
/// Auth pane and `kludge http token` / `show` use.
pub(crate) fn own_tokens(o: &OAuth2State, vars: &BTreeMap<String, String>) -> OAuth2State {
    let mut o = o.clone();
    if owns_tokens(&o, vars) {
        return o;
    }
    if !is_var_ref(&o.access_token) {
        o.access_token.clear();
        o.expires_at = 0;
    }
    let keep_refresh = o.grant == OAuthGrant::RefreshToken
        || (o.grant == OAuthGrant::AuthorizationCode && o.token_key.is_empty());
    if !keep_refresh {
        o.refresh_token.clear();
    }
    o
}

/// `manual:<sha256 of the resolved config>` for a manual OAuth 2.0 auth:
/// token URL, client, secret, grant, scope, user and password.
pub(crate) fn manual_cache_key(o: &OAuth2State, vars: &BTreeMap<String, String>) -> String {
    let mut h = Sha256::new();
    let grant = format!("{:?}", o.grant);
    for s in [
        apply_vars(&o.token_url, vars),
        apply_vars(&o.client_id, vars),
        apply_vars(&o.client_secret, vars),
        grant,
        apply_vars(&o.scope, vars),
        apply_vars(&o.username, vars),
        apply_vars(&o.password, vars),
    ] {
        h.update((s.len() as u64).to_le_bytes());
        h.update(s.as_bytes());
    }
    let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    format!("manual:{hex}")
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(f).await.ok()
}

/// What the shared cache holds for a manual config (no `Debug`: it
/// carries tokens).
pub(crate) enum ManualCache {
    /// No row.
    Missing,
    /// A good token.
    Good(Refreshed),
    /// A stale row (now settled: deleted or cleared); its refresh token,
    /// empty when it had none.
    Stale { refresh_token: String },
}

/// A manual config's cached token, read on the worker (a blocking task:
/// the store `block_on`s). A stale row is settled on the spot.
pub(crate) async fn manual_cached(kv: Arc<dyn KvStore>, key: String) -> ManualCache {
    let now = now_secs();
    let token_key = key.clone();
    let Some(t) = blocking(move || take_cached(&*kv, &key, now))
        .await
        .flatten()
    else {
        return ManualCache::Missing;
    };
    if t.still_good(now) {
        ManualCache::Good(Refreshed {
            access_token: t.access_token,
            refresh_token: t.refresh_token,
            expires_at: t.expires_at,
            fetched_at: t.fetched_at,
            token_key,
        })
    } else {
        ManualCache::Stale {
            refresh_token: t.refresh_token,
        }
    }
}

/// A manual OAuth 2.0 config's token for a send (or `kludge http
/// token`): `Ok(None)` while the request's own token is good and this
/// config's ([`own_tokens`]: fetched for the user `vars` resolve), or there
/// is no token URL; else the shared cache's good token, else one fetched
/// now ([`ensure_fresh`]; a stale cached row - settled, its access token
/// gone - still lends its refresh token to an auth that has none, the only
/// way an authorization-code config gets a new one) and stored back. On
/// `Ok(None)` / `Err` the caller sends `own_tokens(o, vars)`, never `o`'s
/// tokens as they are. The flag: the token came from the shared cache.
pub(crate) async fn fresh_manual(
    o: &OAuth2State,
    vars: &BTreeMap<String, String>,
    kv: Arc<dyn KvStore>,
) -> (Result<Option<Refreshed>, String>, bool) {
    let o = &own_tokens(o, vars);
    let key = (needs_token(o, now_secs()) && !apply_vars(&o.token_url, vars).trim().is_empty())
        .then(|| manual_cache_key(o, vars));
    let shared = match &key {
        Some(k) => manual_cached(kv.clone(), k.clone()).await,
        None => ManualCache::Missing,
    };
    match shared {
        ManualCache::Good(r) => (Ok(Some(r)), true),
        other => {
            let mut o = o.clone();
            if let ManualCache::Stale { refresh_token } = other
                && !refresh_token.is_empty()
                && apply_vars(&o.refresh_token, vars).is_empty()
            {
                o.refresh_token = refresh_token;
            }
            let res = ensure_fresh(&o, vars).await;
            if let (Ok(Some(r)), Some(k)) = (&res, &key) {
                manual_store(kv.clone(), k.clone(), r).await;
            }
            (res, false)
        }
    }
}

/// Cache a manual config's refreshed token.
pub(crate) async fn manual_store(kv: Arc<dyn KvStore>, key: String, r: &Refreshed) {
    let t = CachedToken {
        access_token: r.access_token.clone(),
        refresh_token: r.refresh_token.clone(),
        expires_at: r.expires_at,
        fetched_at: r.fetched_at,
    };
    let _ = blocking(move || store_token(&*kv, &key, &t)).await;
}

/// What a send (or `f`) did about its preset token - never the token.
/// `Debug` leaves the cache key out (it hashes the secrets).
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct PresetOutcome {
    pub name: String,
    pub cache_key: String,
    /// Unix seconds (0 = unknown).
    pub expires_at: i64,
    /// Fetched now (false: the cached one was still good).
    pub fetched: bool,
}

impl std::fmt::Debug for PresetOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PresetOutcome")
            .field("name", &self.name)
            .field("expires_at", &self.expires_at)
            .field("fetched", &self.fetched)
            .finish()
    }
}

/// POST `req`; the body of a 2xx answer. Errors keep the status and the
/// server's OAuth `error` (scrubbed of the config's secrets), never the
/// body.
async fn send_token_request(
    cfg: &PresetConfig,
    req: kludge_oauth::TokenRequest,
) -> Result<Vec<u8>, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| format!("client: {e}"))?;
    let method = req
        .method
        .parse::<reqwest::Method>()
        .map_err(|e| format!("method: {e}"))?;
    let mut b = client.request(method, &req.url).body(req.body);
    for (k, v) in &req.headers {
        b = b.header(k, v);
    }
    let resp = b
        .send()
        .await
        .map_err(|e| cfg.scrub(&format!("token request: {e}")))?;
    let status = resp.status();
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("token response: {e}"))?
        .to_vec();
    if !status.is_success() {
        let why = kludge_oauth::parse_token_response(&bytes)
            .err()
            .filter(|e| e.starts_with("token endpoint:"))
            .map(|e| format!(" ({})", cfg.scrub(&e)))
            .unwrap_or_default();
        return Err(format!("token endpoint answered {}{why}", status.as_u16()));
    }
    Ok(bytes)
}

/// The preset's token: the cached one while it is good (unless `force`),
/// else a refresh (when a refresh token is cached) or the preset's grant,
/// stored back. One fetch in flight per cache key. Returns the token
/// (for the request only) and what happened.
pub(crate) async fn preset_token(
    cfg: &PresetConfig,
    kv: Arc<dyn KvStore>,
    force: bool,
) -> Result<(String, PresetOutcome), String> {
    let key = cfg.cache_key();
    let slot = {
        let mut map = IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
        map.entry(key.clone()).or_default().clone()
    };
    let _held = slot.lock().await;
    let outcome = |t: &CachedToken, fetched: bool| PresetOutcome {
        name: cfg.name().to_string(),
        cache_key: key.clone(),
        expires_at: t.expires_at,
        fetched,
    };
    let kv2 = kv.clone();
    let k2 = key.clone();
    // A stale row is settled here, before the fetch: a failed one leaves
    // no expired token behind (its refresh token is still used below).
    let now = now_secs();
    let cached = blocking(move || take_cached(&*kv2, &k2, now))
        .await
        .flatten();
    if !force
        && let Some(t) = cached.as_ref()
        && t.still_good(now)
    {
        return Ok((t.access_token.clone(), outcome(t, false)));
    }
    let refresh = cached
        .as_ref()
        .map(|t| t.refresh_token.clone())
        .filter(|r| !r.is_empty());
    let mut body = None;
    if let Some(r) = &refresh {
        body = send_token_request(cfg, cfg.refresh_request(r)).await.ok();
    }
    let body = match body {
        Some(b) => b,
        None => send_token_request(cfg, cfg.request()).await?,
    };
    let tok = cfg.parse_response(&body)?;
    let now = now_secs();
    let t = CachedToken {
        access_token: tok.access_token,
        refresh_token: tok.refresh_token.or(refresh).unwrap_or_default(),
        expires_at: tok.expires_in.map(|s| now + s as i64).unwrap_or(0),
        fetched_at: now,
    };
    let (kv2, k2, t2) = (kv.clone(), key.clone(), t.clone());
    let _ = blocking(move || store_token(&*kv2, &k2, &t2)).await;
    Ok((t.access_token.clone(), outcome(&t, true)))
}

/// Tokens are refreshed this long before they expire.
pub(crate) const EARLY_SECS: i64 = 30;
/// A token with no expiry is reused from the in-flight cache this long.
const NO_EXPIRY_REUSE_SECS: i64 = 60;

/// A token a send fetched. Its `Debug` masks both tokens.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Refreshed {
    pub access_token: String,
    pub refresh_token: String,
    /// Unix seconds; 0 = the server gave no expiry.
    pub expires_at: i64,
    /// When it was fetched (Unix seconds).
    pub fetched_at: i64,
    /// The [`manual_cache_key`] it was fetched or cached under (empty from
    /// `fetch` until [`ensure_fresh`] stamps it).
    pub token_key: String,
}

impl std::fmt::Debug for Refreshed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let shown = |t: &str| if t.is_empty() { "" } else { kludge_oauth::MASK };
        f.debug_struct("Refreshed")
            .field("access_token", &shown(&self.access_token))
            .field("refresh_token", &shown(&self.refresh_token))
            .field("expires_at", &self.expires_at)
            .field("fetched_at", &self.fetched_at)
            .field("token_key", &"<cache key, not shown>")
            .finish()
    }
}

impl Refreshed {
    /// Put the tokens on `o`, with the key they belong to
    /// (`OAuth2State::token_key`). An empty refresh token keeps `o`'s only
    /// when it is the same key's (or the refresh-token grant's input):
    /// another user's is never kept beside this one's access token.
    pub(crate) fn apply(&self, o: &mut OAuth2State) {
        o.access_token = self.access_token.clone();
        let same = o.token_key == self.token_key;
        if !self.refresh_token.is_empty() || (!same && o.grant != OAuthGrant::RefreshToken) {
            o.refresh_token = self.refresh_token.clone();
        }
        o.expires_at = self.expires_at;
        o.token_key = self.token_key.clone();
    }

    fn still_good(&self, now: i64) -> bool {
        if self.expires_at > 0 {
            self.expires_at - EARLY_SECS > now
        } else {
            now - self.fetched_at < NO_EXPIRY_REUSE_SECS
        }
    }
}

/// The token is missing or (about to be) expired.
pub(crate) fn needs_token(o: &OAuth2State, now: i64) -> bool {
    o.access_token.is_empty() || (o.expires_at > 0 && now >= o.expires_at - EARLY_SECS)
}

type Slot = Arc<tokio::sync::Mutex<Option<Refreshed>>>;

/// One lock (and the last token) per auth config, process-wide.
static IN_FLIGHT: LazyLock<Mutex<HashMap<String, Slot>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Drop every in-flight slot nobody holds whose token is no longer
/// usable (`Refreshed::still_good` false) or that holds none - the memo
/// a send's refresh leaves, kept in memory only. Called every few minutes
/// by the server's sweep, so an expired access / refresh token does not
/// stay until the next send. A held slot (a fetch in progress) is left.
/// Returns how many went. (The token strings are plain `String`s: there
/// is no zeroize in this crate's types to apply.)
pub(crate) fn sweep_in_flight(now: i64) -> usize {
    let mut map = IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
    let before = map.len();
    map.retain(|_, slot| {
        if Arc::strong_count(slot) > 1 {
            return true;
        }
        match slot.try_lock() {
            Ok(g) => g.as_ref().is_some_and(|r| r.still_good(now)),
            Err(_) => true,
        }
    });
    before - map.len()
}

/// Slots held (tests).
#[cfg(test)]
pub(crate) fn in_flight_has(key: &str) -> bool {
    IN_FLIGHT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains_key(key)
}

/// Tests: put a slot holding `r` under `key`.
#[cfg(test)]
pub(crate) fn in_flight_put(key: &str, r: Option<Refreshed>) {
    IN_FLIGHT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key.to_string(), Arc::new(tokio::sync::Mutex::new(r)));
}

/// The `grant_type=...` form for `grant` (`None`: it can't run unasked).
fn grant_form(
    o: &OAuth2State,
    vars: &BTreeMap<String, String>,
    grant: OAuthGrant,
) -> Result<Vec<(String, String)>, String> {
    let scope = apply_vars(&o.scope, vars);
    let mut form: Vec<(String, String)> = Vec::new();
    match grant {
        OAuthGrant::ClientCredentials => {
            form.push(("grant_type".into(), "client_credentials".into()));
        }
        OAuthGrant::Password => {
            let username = apply_vars(&o.username, vars);
            if username.is_empty() {
                return Err("the password grant needs a username".into());
            }
            form.push(("grant_type".into(), "password".into()));
            form.push(("username".into(), username));
            form.push(("password".into(), apply_vars(&o.password, vars)));
        }
        OAuthGrant::RefreshToken => {
            return Err("no refresh token: paste one in the Refresh token field".into());
        }
        OAuthGrant::AuthorizationCode => {
            return Err("no valid token: authorize again (g, then f)".into());
        }
    }
    if !scope.is_empty() {
        form.push(("scope".into(), scope));
    }
    Ok(form)
}

/// The `refresh_token` grant's form.
pub(crate) fn refresh_form(
    o: &OAuth2State,
    vars: &BTreeMap<String, String>,
) -> Vec<(String, String)> {
    let mut form = vec![
        ("grant_type".to_string(), "refresh_token".to_string()),
        (
            "refresh_token".to_string(),
            apply_vars(&o.refresh_token, vars),
        ),
    ];
    let scope = apply_vars(&o.scope, vars);
    if !scope.is_empty() {
        form.push(("scope".into(), scope));
    }
    form
}

async fn fetch(
    token_url: &str,
    mut form: Vec<(String, String)>,
    client_id: &str,
    client_secret: &str,
    old_refresh: &str,
) -> Result<Refreshed, String> {
    if !client_id.is_empty() {
        form.push(("client_id".into(), client_id.to_string()));
    }
    if !client_secret.is_empty() {
        form.push(("client_secret".into(), client_secret.to_string()));
    }
    match crate::perform_oauth_token_fetch(
        token_url.to_string(),
        form,
        client_id.to_string(),
        client_secret.to_string(),
    )
    .await
    {
        OAuthMsg::Done {
            access_token,
            refresh_token,
            expires_in,
        } => {
            let now = now_secs();
            Ok(Refreshed {
                access_token,
                refresh_token: if refresh_token.is_empty() {
                    old_refresh.to_string()
                } else {
                    refresh_token
                },
                expires_at: if expires_in > 0 { now + expires_in } else { 0 },
                fetched_at: now,
                token_key: String::new(),
            })
        }
        OAuthMsg::Error(e) => Err(e),
    }
}

/// Make the token in `o` fresh: `Ok(None)` when it already is (or there
/// is nothing to fetch it with), `Ok(Some)` with the new tokens, `Err`
/// when a refresh was needed and failed (the send goes on with the old
/// token).
pub(crate) async fn ensure_fresh(
    o: &OAuth2State,
    vars: &BTreeMap<String, String>,
) -> Result<Option<Refreshed>, String> {
    let now = now_secs();
    if !needs_token(o, now) {
        return Ok(None);
    }
    let token_url = apply_vars(&o.token_url, vars);
    if token_url.is_empty() {
        return Ok(None);
    }
    let client_id = apply_vars(&o.client_id, vars);
    let client_secret = apply_vars(&o.client_secret, vars);
    // The cache's key: the memo below is this user's, never another's.
    let key = manual_cache_key(o, vars);
    let slot = {
        let mut map = IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
        map.entry(key.clone()).or_default().clone()
    };
    let mut last = slot.lock().await;
    // Another send refreshed while this one waited: take its token.
    if let Some(r) = last.as_ref()
        && r.access_token != o.access_token
        && r.still_good(now_secs())
    {
        return Ok(Some(r.clone()));
    }
    let refresh = apply_vars(&o.refresh_token, vars);
    let mut got = if !refresh.is_empty() {
        match fetch(
            &token_url,
            refresh_form(o, vars),
            &client_id,
            &client_secret,
            &refresh,
        )
        .await
        {
            Ok(r) => Ok(r),
            Err(e) => match o.grant {
                OAuthGrant::ClientCredentials | OAuthGrant::Password => {
                    let form = grant_form(o, vars, o.grant)?;
                    fetch(&token_url, form, &client_id, &client_secret, "")
                        .await
                        .map_err(|e2| format!("refresh failed ({e}); {e2}"))
                }
                _ => Err(format!("refresh failed: {e}")),
            },
        }
    } else {
        let form = grant_form(o, vars, o.grant)?;
        fetch(&token_url, form, &client_id, &client_secret, "").await
    }?;
    got.token_key = key;
    *last = Some(got.clone());
    Ok(Some(got))
}

/// `exp in 54m` / `expired` for a Unix-seconds expiry (0 = "").
fn exp_text(expires_at: i64, now: i64) -> String {
    if expires_at <= 0 {
        return String::new();
    }
    let s = expires_at - now;
    if s <= 0 {
        "expired".into()
    } else if s < 60 {
        format!("exp in {s}s")
    } else if s < 3600 {
        format!("exp in {}m", s / 60)
    } else {
        format!("exp in {}h", s / 3600)
    }
}

// ---- token presets in the tab ------------------------------------------

use kludge_oauth::PresetId;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use crate::{AuthKind, HttpTab, StatusKind};

/// The most preset choices the Auth row draws at once (plus `off`).
const PRESET_ROW_MAX: usize = 8;

/// The `[start, end)` slice of `items` the Auth row draws: as many as fit
/// in `budget` columns (one space between, `< ` / ` >` where more are
/// hidden), at most `cap`, always including `chosen`; the earliest start
/// that shows it.
pub(crate) fn preset_window(
    items: &[String],
    chosen: usize,
    budget: usize,
    cap: usize,
) -> (usize, usize) {
    let chosen = chosen.min(items.len().saturating_sub(1));
    for start in 0..=chosen {
        let mut used = if start > 0 { 2 } else { 0 };
        let mut end = start;
        while end < items.len() && end - start < cap {
            let w = items[end].len() + usize::from(end > start);
            let more = if end + 1 < items.len() { 2 } else { 0 };
            if end > start && used + w + more > budget {
                break;
            }
            used += w;
            end += 1;
        }
        if chosen < end {
            return (start, end);
        }
    }
    (chosen, (chosen + 1).min(items.len()))
}

impl HttpTab {
    /// The presets this session's HTTP profile defines (the active
    /// profile over `shared`; never the process environment), in display
    /// order.
    pub(crate) fn discovered_presets(&self) -> Vec<PresetId> {
        kludge_oauth::discover(&self.active_env_vars_map())
    }

    /// What the preset rows offer: the discovered presets, and the
    /// request's own when the profile doesn't define it (so it still
    /// shows, and can be turned off).
    fn preset_options(&self) -> Vec<PresetId> {
        let vars = self.active_env_vars_map();
        let mut v = kludge_oauth::discover(&vars);
        let cur = self.auth.preset.trim();
        if !cur.is_empty() && !v.iter().any(|p| p.prefix.eq_ignore_ascii_case(cur)) {
            v.push(PresetId {
                prefix: cur.to_string(),
                name: self.preset_display(cur),
            });
        }
        v
    }

    /// The name preset `stored` is drawn with.
    pub(crate) fn preset_display(&self, stored: &str) -> String {
        match kludge_oauth::normalize_prefix(stored) {
            Some(p) => kludge_oauth::display_name(&p, &self.active_env_vars_map()),
            None => stored.to_string(),
        }
    }

    /// Preset `stored` resolved for a send (`None`: no preset). The error
    /// reads `preset <name>: set <KEY> in the HTTP profile`.
    pub(crate) fn preset_config_for(&self, stored: &str) -> Option<Result<PresetConfig, String>> {
        if stored.trim().is_empty() {
            return None;
        }
        Some(
            PresetConfig::from_profile(stored, &self.active_env_vars_map())
                .map_err(|e| format!("preset {}: {e}", self.preset_display(stored))),
        )
    }

    /// The Headers tab shows the virtual `Authorization` row: a preset is
    /// set or inherited, or the profile defines one.
    pub(crate) fn preset_row_visible(&self) -> bool {
        self.live_preset().is_some() || !self.discovered_presets().is_empty()
    }

    /// ` from folder <path>` / ` from collection <name>` for an inherited
    /// preset, empty for the request's own.
    fn from_suffix(from: &Option<String>) -> String {
        from.as_ref()
            .map(|f| format!(" from {f}"))
            .unwrap_or_default()
    }

    /// Move the request's preset one choice on (`forward`) or back over
    /// `off`, then every option, wrapping. An unconfigured preset can be
    /// chosen: the status line says which key it still needs.
    pub(crate) fn cycle_preset(&mut self, forward: bool) {
        let options = self.preset_options();
        if options.is_empty() {
            self.set_status(
                "no token preset: add <PREFIX>_OAUTH_CLIENT_ID to the HTTP profile".into(),
                StatusKind::Error,
            );
            return;
        }
        let n = options.len() + 1;
        let cur = options
            .iter()
            .position(|p| p.prefix.eq_ignore_ascii_case(self.auth.preset.trim()))
            .map_or(0, |i| i + 1);
        let next = if forward {
            (cur + 1) % n
        } else {
            (cur + n - 1) % n
        };
        self.auth.preset = match next {
            0 => String::new(),
            i => options[i - 1].prefix.clone(),
        };
        self.dirty = true;
        if next == 0 {
            self.set_status("token preset: off".into(), StatusKind::Info);
            return;
        }
        let name = options[next - 1].name.clone();
        match self.preset_config_for(&self.auth.preset.clone()) {
            Some(Err(e)) => self.set_status(e, StatusKind::Error),
            _ => self.set_status(
                format!("token preset: {name} (f gets a token, o clears)"),
                StatusKind::Info,
            ),
        }
        self.fill_preset_memo();
    }

    /// The memo's entry for the request's preset (its own or inherited),
    /// filled from the shared cache when this session has none (a
    /// restart, another session): one
    /// store get per key per token generation - a miss is kept as `0`
    /// ("no token") until the generation moves. Whether it learnt an
    /// expiry (the rows change). Called from `poll` and when the preset
    /// or the request changes; never from `render`.
    pub(crate) fn fill_preset_memo(&mut self) -> bool {
        let Some((preset, _)) = self.live_preset() else {
            return false;
        };
        let Some(Ok(cfg)) = self.preset_config_for(&preset) else {
            return false;
        };
        let key = cfg.cache_key();
        if self.preset_memo.contains_key(&key) {
            return false;
        }
        let exp = cached_token(&*self.kv, &key)
            .filter(|t| !t.access_token.is_empty())
            .map_or(0, |t| t.expires_at);
        self.preset_memo.insert(key, exp);
        exp != 0
    }

    /// `f` with a preset set (or inherited): its token now - the cached
    /// one while it is good (as a send would), else a fresh one. `o` then
    /// `f` forces one.
    pub(crate) fn fetch_preset_token(&mut self) {
        if self.preset_rx.is_some() {
            self.set_status("preset: fetch already in flight".into(), StatusKind::Info);
            return;
        }
        let Some((preset, from)) = self.live_preset() else {
            return;
        };
        let from = Self::from_suffix(&from);
        let Some(cfg) = self.preset_config_for(&preset) else {
            return;
        };
        let cfg = match cfg {
            Ok(c) => c,
            Err(e) => {
                self.set_status(e, StatusKind::Error);
                return;
            }
        };
        let (tx, rx) = std::sync::mpsc::channel();
        self.preset_rx = Some(rx);
        let kv = self.kv.clone();
        self.set_status(
            format!("preset {}{from}: getting a token", cfg.name()),
            StatusKind::Info,
        );
        self.rt.spawn(async move {
            let r = preset_token(&cfg, kv, false)
                .await
                .map(|(_, out)| (out, from.clone()))
                .map_err(|e| format!("preset {}{from}: {e}", cfg.name()));
            let _ = tx.send(r);
        });
    }

    /// `o`: clear the request's tokens - the manual ones on its auth and
    /// the shared cache's rows for its preset (its own or inherited) and
    /// its manual config.
    pub(crate) fn clear_request_tokens(&mut self) {
        let mut keys = Vec::new();
        if self.auth.kind == AuthKind::OAuth2 && !self.auth.oauth.token_url.trim().is_empty() {
            let vars = self.merged_vars_map();
            keys.push(manual_cache_key(&self.auth.oauth, &vars));
            forget_inflight(&self.auth.oauth, &vars);
        }
        if let Some((preset, _)) = self.live_preset()
            && let Some(Ok(cfg)) = self.preset_config_for(&preset)
        {
            keys.push(cfg.cache_key());
        }
        let o = &mut self.auth.oauth;
        if !o.access_token.is_empty() || !o.refresh_token.is_empty() || o.expires_at != 0 {
            self.dirty = true;
        }
        o.access_token.clear();
        o.refresh_token.clear();
        o.expires_at = 0;
        o.token_key.clear();
        o.last_state.clear();
        o.last_code_verifier.clear();
        for k in &keys {
            self.preset_memo.remove(k);
        }
        let n = forget_tokens(&*self.kv, &keys);
        self.set_status(
            format!("oauth: cleared tokens ({n} cached)"),
            StatusKind::Info,
        );
    }

    /// The periodic prune (from `poll`): at most once per
    /// [`PRUNE_EVERY`] per process (the stamp is taken before the thread
    /// starts, so another session does not start one too), on a
    /// `kludge-http-tokens` thread - never a table scan on this one.
    pub(crate) fn maybe_prune_tokens(&mut self) {
        if self.prune_job.as_ref().is_some_and(|h| h.is_finished())
            && let Some(h) = self.prune_job.take()
        {
            let _ = h.join();
        }
        let Some(stamp) = &self.prune_stamp else {
            return;
        };
        if self.prune_job.is_some() || !prune_due(stamp, Instant::now()) {
            return;
        }
        let kv = self.kv.clone();
        self.prune_job = std::thread::Builder::new()
            .name("kludge-http-tokens".into())
            .spawn(move || prune_expired(&*kv, now_secs()))
            .ok();
    }

    /// A moved token generation (a fetch or a clear anywhere) drops the
    /// expiry memo; whether it did. Runs in `poll` before the drains.
    pub(crate) fn sync_token_generation(&mut self) -> bool {
        let g = tokens_generation();
        if g == self.preset_gen {
            return false;
        }
        self.preset_gen = g;
        let had = !self.preset_memo.is_empty();
        self.preset_memo.clear();
        had
    }

    /// Merge an `f` preset fetch. Returns whether one arrived.
    pub(crate) fn drain_preset(&mut self) -> bool {
        let Some(rx) = self.preset_rx.as_ref() else {
            return false;
        };
        match rx.try_recv() {
            Ok(Ok((out, from))) => {
                self.preset_rx = None;
                let exp = exp_text(out.expires_at, now_secs());
                self.preset_memo
                    .insert(out.cache_key.clone(), out.expires_at);
                let what = if out.fetched { "fetched" } else { "cached" };
                let exp = if exp.is_empty() {
                    String::new()
                } else {
                    format!(" ({exp})")
                };
                self.set_status(
                    format!("preset {}{from}: token {what}{exp}", out.name),
                    StatusKind::Info,
                );
                true
            }
            Ok(Err(e)) => {
                self.preset_rx = None;
                self.set_status(e, StatusKind::Error);
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.preset_rx = None;
                false
            }
        }
    }

    /// A send's preset outcome: the memo, and the status suffix.
    pub(crate) fn note_preset(&mut self, out: Option<PresetOutcome>) -> String {
        let Some(out) = out else {
            return String::new();
        };
        self.preset_memo
            .insert(out.cache_key.clone(), out.expires_at);
        if out.fetched {
            format!(" | {} preset token fetched", out.name)
        } else {
            format!(" | {} preset token", out.name)
        }
    }

    /// The selected preset's expiry as this session last saw it.
    fn preset_expiry_text(&self, cfg: &PresetConfig) -> String {
        self.preset_memo
            .get(&cfg.cache_key())
            .map(|e| exp_text(*e, now_secs()))
            .unwrap_or_default()
    }

    /// Keys on the Headers tab's virtual `Authorization` row. `true`: taken.
    pub(crate) fn handle_preset_row_key(&mut self, code: crossterm::event::KeyCode) -> bool {
        use crossterm::event::KeyCode;
        if !self.preset_row_visible() {
            self.preset_row_focus = false;
            return false;
        }
        if !self.preset_row_focus {
            if matches!(code, KeyCode::Char('k') | KeyCode::Up) && self.headers_cursor == 0 {
                self.preset_row_focus = true;
                return true;
            }
            return false;
        }
        match code {
            KeyCode::Char('j') | KeyCode::Down => {
                self.preset_row_focus = false;
                true
            }
            // `t` / `Enter`: off -> each preset -> off (`Space` is the
            // leader).
            KeyCode::Char('t') | KeyCode::Enter => {
                self.cycle_preset(true);
                true
            }
            KeyCode::Char('f') if self.live_preset().is_some() => {
                self.fetch_preset_token();
                true
            }
            KeyCode::Char('o') => {
                self.clear_request_tokens();
                true
            }
            KeyCode::Char('a') => {
                self.preset_row_focus = false;
                false
            }
            // Up (to the URL bar), sub-tab and column keys go on.
            KeyCode::Char('k' | 'h' | 'l' | 'H' | 'L')
            | KeyCode::Up
            | KeyCode::Tab
            | KeyCode::BackTab
            | KeyCode::Left
            | KeyCode::Right => false,
            _ => true,
        }
    }

    /// The Headers tab's virtual row: `Authorization  Bearer ********
    /// (JWT preset)` when a preset is set (`(JWT preset from folder a)`
    /// when inherited), else what `Enter` offers.
    pub(crate) fn preset_header_line(&self) -> Line<'static> {
        let selected = self.preset_row_focus && self.focused == crate::Pane::Request;
        let prefix = Span::styled(
            if selected { "> " } else { "  " },
            Style::default()
                .fg(if selected {
                    Color::LightMagenta
                } else {
                    Color::DarkGray
                })
                .bold(),
        );
        let dim = Style::default().fg(Color::DarkGray);
        let live = self.live_preset();
        let on = live.is_some();
        let mut spans = vec![
            prefix,
            Span::styled(
                if on { " [x] " } else { " [ ] " },
                Style::default().fg(if on {
                    Color::LightGreen
                } else {
                    Color::DarkGray
                }),
            ),
            Span::raw(" "),
            Span::styled(
                format!("{:<20}", "Authorization"),
                if on {
                    Style::default().fg(Color::LightBlue)
                } else {
                    dim
                },
            ),
            Span::raw(" "),
        ];
        if let Some((preset, from)) = live {
            spans.push(Span::styled(
                format!("Bearer {}", kludge_oauth::MASK),
                Style::default().fg(Color::LightYellow),
            ));
            spans.push(Span::styled(
                format!(
                    "  ({} preset{})",
                    self.preset_display(&preset),
                    Self::from_suffix(&from)
                ),
                dim.italic(),
            ));
            match self.preset_config_for(&preset) {
                Some(Ok(cfg)) => {
                    let exp = self.preset_expiry_text(&cfg);
                    if !exp.is_empty() {
                        spans.push(Span::styled(format!("  token {exp}"), dim));
                    }
                }
                Some(Err(e)) => {
                    spans.push(Span::styled(
                        format!("  {e}"),
                        Style::default().fg(Color::LightRed),
                    ));
                }
                None => {}
            }
        } else {
            let names: Vec<String> = self
                .discovered_presets()
                .into_iter()
                .map(|p| p.name)
                .collect();
            spans.push(Span::styled(
                format!("(token preset off - Enter: {})", names.join(" / ")),
                dim.italic(),
            ));
        }
        Line::from(spans)
    }

    /// The Auth tab of a request inheriting a preset: `inherits token
    /// preset JWT from folder a  token exp in 52m`, then what it sends and
    /// the keys. Never the token.
    pub(crate) fn inherited_preset_lines(&self) -> Vec<Line<'static>> {
        let dim = Style::default().fg(Color::DarkGray);
        let Some((preset, from)) = self.live_preset() else {
            return Vec::new();
        };
        let mut first = vec![Span::styled(
            format!(
                "inherits token preset {}{}",
                self.preset_display(&preset),
                Self::from_suffix(&from)
            ),
            dim.bold(),
        )];
        match self.preset_config_for(&preset) {
            Some(Ok(cfg)) => {
                let exp = self.preset_expiry_text(&cfg);
                if !exp.is_empty() {
                    first.push(Span::styled(format!("  token {exp}"), dim));
                }
            }
            Some(Err(e)) => first.push(Span::styled(
                format!("  {e}"),
                Style::default().fg(Color::LightRed),
            )),
            None => {}
        }
        vec![
            Line::from(first),
            Line::styled(
                "  sends Authorization: Bearer (its token) | f gets it, o clears",
                dim.italic(),
            ),
        ]
    }

    /// The Auth tab's `Preset token` row (OAuth 2.0), after its label, in
    /// `budget` columns on one line: `off` and every preset, the chosen
    /// one in brackets (red when it is missing a key - the status line
    /// says which), scrolled to keep the choice in view; then the token's
    /// expiry when there is room.
    pub(crate) fn preset_auth_spans(&self, budget: usize) -> Vec<Span<'static>> {
        let dim = Style::default().fg(Color::DarkGray);
        let options = self.preset_options();
        if options.is_empty() {
            return vec![Span::styled(
                "none - add <PREFIX>_OAUTH_CLIENT_ID to the HTTP profile",
                dim.italic(),
            )];
        }
        let vars = self.active_env_vars_map();
        let cur = self.auth.preset.trim();
        let chosen = options
            .iter()
            .position(|p| p.prefix.eq_ignore_ascii_case(cur))
            .map_or(0, |i| i + 1);
        // (text, configured) for `off` and each option.
        let mut items: Vec<(String, bool)> = vec![("off".into(), true)];
        items.extend(options.iter().map(|p| {
            (
                p.name.clone(),
                PresetConfig::from_profile(&p.prefix, &vars).is_ok(),
            )
        }));
        let texts: Vec<String> = items
            .iter()
            .enumerate()
            .map(|(i, (t, _))| {
                if i == chosen {
                    format!("[{t}]")
                } else {
                    t.clone()
                }
            })
            .collect();
        let (start, end) = preset_window(&texts, chosen, budget, PRESET_ROW_MAX + 1);
        let mut spans = Vec::new();
        let mut used = 0;
        if start > 0 {
            spans.push(Span::styled("< ", dim));
            used += 2;
        }
        for i in start..end {
            if i > start {
                spans.push(Span::raw(" "));
                used += 1;
            }
            let ok = items[i].1;
            let style = if i == chosen {
                Style::default()
                    .fg(if ok {
                        Color::LightYellow
                    } else {
                        Color::LightRed
                    })
                    .bold()
            } else if ok && i > 0 {
                Style::default()
            } else {
                dim
            };
            used += texts[i].len();
            spans.push(Span::styled(texts[i].clone(), style));
        }
        if end < texts.len() {
            spans.push(Span::styled(" >", dim));
            used += 2;
        }
        if chosen > 0
            && let Some(Ok(cfg)) = self.preset_config_for(cur)
        {
            let exp = self.preset_expiry_text(&cfg);
            let tail = format!("  token {exp}");
            if !exp.is_empty() && used + tail.len() <= budget {
                spans.push(Span::styled(tail, dim));
            }
        }
        spans
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// The sweep drops an expired or empty slot nobody holds, keeps a
    /// good one and a held one. Keys are this test's own (the map is
    /// process-wide; other tests' keys are never asserted on).
    #[test]
    fn the_sweep_drops_expired_in_flight_slots_and_keeps_good_or_held_ones() {
        let r = |expires_at: i64| Refreshed {
            access_token: "at".into(),
            refresh_token: String::new(),
            expires_at,
            fetched_at: 1,
            token_key: String::new(),
        };
        let now = 10_000;
        in_flight_put("sweep-test:expired", Some(r(now - 1)));
        in_flight_put("sweep-test:empty", None);
        in_flight_put("sweep-test:good", Some(r(now + 3600)));
        in_flight_put("sweep-test:held", Some(r(now - 1)));
        let held = IN_FLIGHT
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get("sweep-test:held")
            .cloned()
            .unwrap();
        let guard = held.try_lock().unwrap();
        sweep_in_flight(now);
        assert!(!in_flight_has("sweep-test:expired"));
        assert!(!in_flight_has("sweep-test:empty"));
        assert!(in_flight_has("sweep-test:good"));
        assert!(in_flight_has("sweep-test:held"), "a send holds it");
        drop(guard);
        drop(held);
        sweep_in_flight(now);
        assert!(!in_flight_has("sweep-test:held"));
        forget_test_key("sweep-test:good");
    }

    fn forget_test_key(k: &str) {
        IN_FLIGHT
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(k);
    }

    /// A refreshed token's `Debug` (a log line, a panic) shows neither
    /// token nor the cache key.
    #[test]
    fn a_refreshed_debug_never_shows_a_token() {
        let r = Refreshed {
            access_token: "at-fake-1".into(),
            refresh_token: "rt-fake-2".into(),
            expires_at: 5,
            fetched_at: 1,
            token_key: "manual:keyfake3".into(),
        };
        let shown = format!("{r:?}");
        for s in ["at-fake-1", "rt-fake-2", "keyfake3"] {
            assert!(!shown.contains(s), "{s} leaked: {shown}");
        }
        assert!(shown.contains("expires_at: 5"), "{shown}");
    }

    use crate::test_support::{net_rt, respond, serve};

    fn token_server(calls: Arc<AtomicUsize>, delay_ms: u64) -> String {
        serve(move |req, s| {
            if req.path.starts_with("/token") {
                let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                let body = format!(
                    r#"{{"access_token":"new-{n}","refresh_token":"r-{n}","expires_in":3600,"grant":"{}"}}"#,
                    if req.body.contains("grant_type=refresh_token") {
                        "refresh"
                    } else if req.body.contains("grant_type=client_credentials") {
                        "cc"
                    } else {
                        "other"
                    }
                );
                respond(s, 200, "application/json", &body);
            } else {
                respond(s, 404, "text/plain", "no");
            }
        })
    }

    fn expired(base: &str, grant: OAuthGrant, refresh: &str, client: &str) -> OAuth2State {
        OAuth2State {
            grant,
            token_url: format!("{base}/token"),
            client_id: client.into(),
            access_token: "old".into(),
            refresh_token: refresh.into(),
            expires_at: now_secs() - 5,
            ..OAuth2State::default()
        }
    }

    #[test]
    fn a_fresh_token_is_left_alone() {
        let o = OAuth2State {
            access_token: "t".into(),
            expires_at: now_secs() + 3600,
            ..OAuth2State::default()
        };
        assert!(!needs_token(&o, now_secs()));
        let soon = OAuth2State {
            expires_at: now_secs() + 10,
            ..o.clone()
        };
        assert!(needs_token(&soon, now_secs()), "inside the 30 s margin");
        let rt = net_rt();
        assert_eq!(rt.block_on(ensure_fresh(&o, &BTreeMap::new())), Ok(None));
    }

    /// Plan test 4: an expired token with a refresh token -> one refresh;
    /// two concurrent sends -> still one; client credentials with no
    /// refresh token re-run their grant; auth code asks.
    #[test]
    fn expired_tokens_refresh_once() {
        let rt = net_rt();
        let calls = Arc::new(AtomicUsize::new(0));
        let base = token_server(calls.clone(), 150);
        let vars = BTreeMap::new();

        let o = expired(&base, OAuthGrant::AuthorizationCode, "r-0", "concurrent");
        let (a, b) =
            rt.block_on(async { tokio::join!(ensure_fresh(&o, &vars), ensure_fresh(&o, &vars)) });
        let (a, b) = (a.unwrap().unwrap(), b.unwrap().unwrap());
        assert_eq!(calls.load(Ordering::SeqCst), 1, "one refresh for two sends");
        assert_eq!(a, b);
        assert_eq!(a.access_token, "new-1");
        assert_eq!(a.refresh_token, "r-1");
        assert!(a.expires_at > now_secs() + 3000);

        let cc = expired(&base, OAuthGrant::ClientCredentials, "", "cc");
        let r = rt.block_on(ensure_fresh(&cc, &vars)).unwrap().unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(r.access_token, "new-2");

        let code = expired(&base, OAuthGrant::AuthorizationCode, "", "code");
        let e = rt.block_on(ensure_fresh(&code, &vars)).unwrap_err();
        assert!(e.contains("authorize again"), "{e}");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    fn tok(access: &str, refresh: &str, expires_at: i64, fetched_at: i64) -> CachedToken {
        CachedToken {
            access_token: access.into(),
            refresh_token: refresh.into(),
            expires_at,
            fetched_at,
        }
    }

    fn put(kv: &dyn KvStore, key: &str, t: &CachedToken) -> Vec<u8> {
        let bytes = serde_json::to_vec(t).unwrap();
        kv.put(TOKENS_TABLE, key.as_bytes(), &bytes).unwrap();
        bytes
    }

    fn raw(kv: &dyn KvStore, key: &str) -> Option<Vec<u8>> {
        kv.get(TOKENS_TABLE, key.as_bytes()).unwrap()
    }

    /// The prune rule over a real store, `now` a parameter: good rows stay
    /// byte for byte; stale ones without a refresh token (inside the 30 s
    /// margin, a no-expiry one over a minute old, an unreadable one) go;
    /// a stale one with a refresh token keeps only that; an already
    /// cleared one is left alone; the generation moves; a second run
    /// changes nothing.
    #[test]
    fn prune_expired_deletes_clears_and_keeps_good_rows() {
        let kv = kludge_storage::SqliteStore::open_in_memory().unwrap();
        let now = 2_000_000_000;
        let good = put(&kv, "preset:A:1", &tok("a-1", "", now + 3600, now - 10));
        let fresh = put(&kv, "manual:fresh", &tok("a-2", "", 0, now - 30));
        let good_r = put(&kv, "manual:goodr", &tok("a-3", "r-3", now + 31, now));
        put(&kv, "preset:B:2", &tok("b-1", "", now + 30, now - 3570));
        put(&kv, "manual:old", &tok("c-1", "", 0, now - 61));
        put(&kv, "manual:exp", &tok("d-1", "r-d", now - 5, now - 3605));
        let done = put(&kv, "manual:done", &tok("", "r-e", 0, now - 9000));
        kv.put(TOKENS_TABLE, b"preset:C:3", b"not json").unwrap();

        let gen0 = tokens_generation();
        let p = prune_expired(&kv, now);
        assert_eq!(
            p,
            Pruned {
                deleted: 3,
                cleared: 1
            }
        );
        assert!(tokens_generation() > gen0, "the generation moved");
        assert_eq!(raw(&kv, "preset:A:1"), Some(good));
        assert_eq!(raw(&kv, "manual:fresh"), Some(fresh));
        assert_eq!(raw(&kv, "manual:goodr"), Some(good_r));
        assert_eq!(raw(&kv, "manual:done"), Some(done), "already cleared");
        for gone in ["preset:B:2", "manual:old", "preset:C:3"] {
            assert_eq!(raw(&kv, gone), None, "{gone}");
        }
        assert_eq!(
            cached_token(&kv, "manual:exp"),
            Some(tok("", "r-d", 0, now - 3605)),
            "the refresh token kept, the access token cleared"
        );
        assert_eq!(
            p.log_line().as_deref(),
            Some("oauth tokens: 3 expired removed, 1 kept for their refresh token")
        );
        assert_eq!(prune_expired(&kv, now), Pruned::default());
        assert_eq!(Pruned::default().log_line(), None);
        assert_eq!(kv.len(TOKENS_TABLE).unwrap(), 5);
    }

    /// A row whose preset fetch holds its in-flight slot is left to it.
    #[test]
    fn prune_expired_skips_a_row_with_a_fetch_in_flight() {
        let kv = kludge_storage::SqliteStore::open_in_memory().unwrap();
        let now = 2_000_000_000;
        let key = "preset:INFLIGHT:prune-test";
        put(&kv, key, &tok("x", "", now - 100, now - 3700));
        let slot = IN_FLIGHT
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(key.to_string())
            .or_default()
            .clone();
        let held = slot.try_lock().unwrap();
        assert_eq!(prune_expired(&kv, now), Pruned::default());
        assert!(raw(&kv, key).is_some());
        drop(held);
        assert_eq!(prune_expired(&kv, now).deleted, 1);
        assert!(raw(&kv, key).is_none());
        IN_FLIGHT
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
    }

    /// The periodic stamp: due once, not again inside the window, due
    /// again after it.
    #[test]
    fn prune_due_once_per_window() {
        let stamp = Mutex::new(None);
        let t0 = Instant::now();
        assert!(prune_due(&stamp, t0));
        assert!(!prune_due(&stamp, t0));
        assert!(!prune_due(
            &stamp,
            t0 + PRUNE_EVERY - Duration::from_secs(1)
        ));
        assert!(prune_due(&stamp, t0 + PRUNE_EVERY));
        assert!(!prune_due(&stamp, t0 + PRUNE_EVERY));
    }
}
