//! Environment profiles in the database.
//!
//! A profile is a named set of `KEY=value` pairs in two parts (`http`
//! for `{{KEY}}`, `env` for the process environment a session hands its
//! children) plus the HTTP tab's cookie jar for it; the model itself is
//! the pure `kludge-profiles` crate, re-exported here. One row per
//! profile in [`ENV_PROFILES_TABLE`] (key = the name, value = the
//! [`EnvProfile`] as JSON). Every save whose vars changed pushes the
//! replaced profile to [`ENV_HISTORY_TABLE`] as `<name>/<unix_ms>`; the
//! newest [`ENV_HISTORY_KEEP`] per profile are kept. [`ENV_META_TABLE`]
//! holds the last-saved time per profile and the HTTP-migration marker.
//!
//! The HTTP and Settings tabs share this through `kludge-storage`, so
//! neither depends on the other. Which profile is *active* is not stored
//! here: it is per session (the app shell's `profile_active`).
//!
//! Secrets are plain rows (like the HTTP tab's auth fields) - no
//! encryption at rest.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub use kludge_profiles::{
    CLOUD_SEED_KEYS, DEFAULT_PROFILES, Dotenv, DotenvError, EnvProfile, EnvVar, MASK, MergeCounts,
    RawCounts, SHARED_PROFILE, Section, SectionedDotenv, SetOutcome, dotenv_line, is_secret_key,
    is_valid_key, is_valid_profile_name, normalize_profile_name, parse_dotenv, parse_sections,
    section_marker, template_base, to_dotenv, to_sectioned_dotenv,
};

use crate::traits::{KvHandle, StorageResult};

/// One row per profile: key = name, value = [`EnvProfile`] JSON.
pub const ENV_PROFILES_TABLE: &str = "env/profiles";
/// Previous versions: key = `<name>/<unix_ms>`, value = the replaced profile.
pub const ENV_HISTORY_TABLE: &str = "env/history";
/// `saved/<name>` = last save (unix ms); `http_migrated` = the marker.
pub const ENV_META_TABLE: &str = "env/meta";
/// History entries kept per profile.
pub const ENV_HISTORY_KEEP: usize = 20;

/// The HTTP tab's own environments from before the env store, migrated once.
const HTTP_ENVS_TABLE: &str = "http/envs";
const META_HTTP_MIGRATED: &str = "http_migrated";
/// Set once every profile got the empty [`CLOUD_SEED_KEYS`] it lacked.
const META_CLOUD_KEYS: &str = "cloud_keys_v1";
/// Set once every profile got the keys [`CLOUD_SEED_KEYS`] gained after
/// v1 ([`CLOUD_KEYS_V2`]).
const META_CLOUD_KEYS_V2: &str = "cloud_keys_v2";
/// The seed keys added after `cloud_keys_v1` ran: a store that already
/// ran v1 gets only these, so a v1 key the user deleted stays deleted.
const CLOUD_KEYS_V2: &[&str] = &["CLOUD_LOGIN_URL"];
/// Set once every profile got the keys [`CLOUD_SEED_KEYS`] gained after
/// v2 ([`CLOUD_KEYS_V3`]).
const META_CLOUD_KEYS_V3: &str = "cloud_keys_v3";
/// The seed keys added after `cloud_keys_v2` ran (resource-scoped
/// browsing): a store that ran v2 gets only these.
const CLOUD_KEYS_V3: &[&str] = &["S3_BUCKETS", "DYNAMODB_TABLES"];
/// Set once every profile got the v3.29 Adapt keys ([`CLOUD_KEYS_V4`]).
/// No longer seeded (v3.30: the Adapt view discovers its tables): the
/// marker stays so a store's history reads the same.
const META_CLOUD_KEYS_V4: &str = "cloud_keys_v4";
/// Set once the empty v3.29 Adapt keys ([`CLOUD_KEYS_V4`]) were removed
/// (`unseed_adapt_keys`).
const META_CLOUD_KEYS_V5: &str = "cloud_keys_v5";
/// The keys the v3.29 seed (`cloud_keys_v4`) added for the Adapt view:
/// `unseed_adapt_keys` removes them where empty, once.
const CLOUD_KEYS_V4: &[&str] = &[
    "ADAPT_PROVIDER_TABLE",
    "ADAPT_RBAC_TABLE",
    "ADAPT_INSTALL_TABLE",
    "ADAPT_RUNTIME_TABLE",
    "ADAPT_LIVE_PREFIX",
    "ADAPT_VALKEY",
    "ADAPT_EXTRA_TABLES",
];
/// Set once the empty `VALKEY_URL` the v3.18 seed added was removed.
const META_VALKEY_UNSEEDED: &str = "valkey_url_unseeded_v1";
/// Set once the `*.example` profiles a v3.18.0 Bruno import made were
/// folded into their base profile.
const META_EXAMPLES_FOLDED: &str = "example_profiles_folded_v1";
const META_SAVED_PREFIX: &str = "saved/";

static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Bumped by every profile write in this process. Tabs that cache a
/// profile compare it on `poll` and re-read when it moved - a write from
/// another session (or a CLI import through the server) then reaches
/// them without a message.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

fn bump() {
    GENERATION.fetch_add(1, Ordering::AcqRel);
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// The status-line tail for [`EnvStore::save_edit`]'s answer: ` | new
/// keys also added, empty, to qa, prod` (empty when it touched none).
pub fn copied_note(profiles: &[String]) -> String {
    if profiles.is_empty() {
        return String::new();
    }
    format!(" | new keys also added, empty, to {}", profiles.join(", "))
}

/// One saved-over version of a profile.
#[derive(Clone, Debug, PartialEq)]
pub struct EnvHistoryEntry {
    /// The history row key (`<name>/<unix_ms>`) - pass to
    /// [`EnvStore::restore`].
    pub id: String,
    pub saved_ms: u64,
    pub profile: EnvProfile,
}

/// What [`EnvStore::migrate_http_envs`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MigrationReport {
    /// Already migrated earlier: nothing ran.
    pub skipped: bool,
    /// HTTP envs merged into a profile of the same name.
    pub merged: Vec<String>,
    /// HTTP envs that became new profiles.
    pub added: Vec<String>,
    /// `(profile, key)` where the profile had another value; the HTTP
    /// value won.
    pub conflicts: Vec<(String, String)>,
    /// `(env, key)` of disabled HTTP vars, which were not migrated (the
    /// old row still has them).
    pub disabled: Vec<(String, String)>,
    pub errors: Vec<String>,
}

impl MigrationReport {
    /// One log line per event.
    pub fn log_lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        for n in &self.merged {
            out.push(format!(
                "profiles: merged HTTP env `{n}` into profile `{n}`"
            ));
        }
        for n in &self.added {
            out.push(format!("profiles: HTTP env `{n}` became profile `{n}`"));
        }
        for (p, k) in &self.conflicts {
            out.push(format!(
                "profiles: conflict in `{p}`: `{k}` had another value; the HTTP env's value won"
            ));
        }
        for (e, k) in &self.disabled {
            out.push(format!(
                "profiles: HTTP env `{e}`: disabled var `{k}` not migrated (dropped with the legacy row)"
            ));
        }
        out.extend(
            self.errors
                .iter()
                .map(|e| format!("profiles: migrate: {e}")),
        );
        out
    }
}

/// The environment profiles over any [`KvHandle`].
#[derive(Clone)]
pub struct EnvStore {
    kv: KvHandle,
}

/// `name` normalized (lowercase), or why it is no name.
fn check_name(name: &str) -> StorageResult<String> {
    let n = normalize_profile_name(name);
    if is_valid_profile_name(&n) {
        Ok(n)
    } else {
        Err(format!(
            "bad profile name `{name}` (letters, digits, - _ . only)"
        ))
    }
}

fn decode(name: &str, bytes: &[u8]) -> StorageResult<EnvProfile> {
    serde_json::from_slice(bytes).map_err(|e| format!("profile `{name}`: {e}"))
}

impl EnvStore {
    /// Wrap `kv`. Opens nothing; tables are created on first write.
    pub fn new(kv: KvHandle) -> Self {
        Self { kv }
    }

    /// Every profile: [`DEFAULT_PROFILES`] first (in that order), then
    /// the rest by name.
    pub fn load_all(&self) -> StorageResult<Vec<EnvProfile>> {
        let mut out = Vec::new();
        for (k, v) in self.kv.iter(ENV_PROFILES_TABLE, 0, usize::MAX)? {
            let name = String::from_utf8_lossy(&k).into_owned();
            out.push(decode(&name, &v)?);
        }
        let rank = |n: &str| {
            DEFAULT_PROFILES
                .iter()
                .position(|d| *d == n)
                .unwrap_or(DEFAULT_PROFILES.len())
        };
        out.sort_by(|a, b| rank(&a.name).cmp(&rank(&b.name)).then(a.name.cmp(&b.name)));
        Ok(out)
    }

    /// The profile names, in [`EnvStore::load_all`] order.
    pub fn list(&self) -> StorageResult<Vec<String>> {
        Ok(self.load_all()?.into_iter().map(|p| p.name).collect())
    }

    /// The profile called `name`, `None` when there is none.
    /// Names are case-insensitive: `QA` finds `qa`.
    pub fn load(&self, name: &str) -> StorageResult<Option<EnvProfile>> {
        let name = check_name(name)?;
        match self.kv.get(ENV_PROFILES_TABLE, name.as_bytes())? {
            Some(b) => Ok(Some(decode(&name, &b)?)),
            None => Ok(None),
        }
    }

    /// Save `p`. When its vars (either part) differ from the stored
    /// ones, the stored profile goes to history first (trimmed to
    /// [`ENV_HISTORY_KEEP`]).
    /// The name is stored lowercase (`QA` saves as `qa`).
    pub fn save(&self, p: &EnvProfile) -> StorageResult<()> {
        let name = check_name(&p.name)?;
        let owned;
        let p = if name == p.name {
            p
        } else {
            owned = EnvProfile { name, ..p.clone() };
            &owned
        };
        let now = now_ms();
        if let Some(prev) = self.load(&p.name)?
            && !prev.same_vars(p)
        {
            self.push_history(&prev, now)?;
        }
        self.write(p, now)
    }

    /// Save a person's edit of `p` (the profile grid's `w` in the Settings
    /// and HTTP tabs, raw mode, `kludge profile set` / `import`): a
    /// [`EnvStore::save`], then every key the edit created
    /// ([`EnvProfile::created_since`] the stored version) is added, empty
    /// and as a placeholder with its secret flag, to the same part of
    /// every other profile that lacks it - so each profile shows the key
    /// to fill, and nothing changes until it is. A profile with no stored
    /// version (a new one) creates no keys. [`SHARED_PROFILE`] neither
    /// gives nor receives copies. Returns the profiles that got a key, in
    /// [`EnvStore::load_all`] order.
    pub fn save_edit(&self, p: &EnvProfile) -> StorageResult<Vec<String>> {
        let name = check_name(&p.name)?;
        let before = self.load(&name)?;
        self.save(p)?;
        let Some(before) = before else {
            return Ok(Vec::new());
        };
        if name == SHARED_PROFILE {
            return Ok(Vec::new());
        }
        let created = p.created_since(&before);
        if created.is_empty() {
            return Ok(Vec::new());
        }
        let mut touched = Vec::new();
        for mut other in self.load_all()? {
            if other.name == name || other.name == SHARED_PROFILE {
                continue;
            }
            let mut added = false;
            for (s, v) in &created {
                added |= other.add_placeholder(*s, v);
            }
            if added {
                self.save(&other)?;
                touched.push(other.name);
            }
        }
        Ok(touched)
    }

    fn write(&self, p: &EnvProfile, now: u64) -> StorageResult<()> {
        let bytes = serde_json::to_vec(p).map_err(|e| e.to_string())?;
        self.kv.put(ENV_PROFILES_TABLE, p.name.as_bytes(), &bytes)?;
        self.kv.put(
            ENV_META_TABLE,
            format!("{META_SAVED_PREFIX}{}", p.name).as_bytes(),
            now.to_string().as_bytes(),
        )?;
        bump();
        Ok(())
    }

    /// Replace only the cookie jar of `name` (no history: cookies churn
    /// with every response). A missing profile is left missing.
    pub fn set_cookies(&self, name: &str, cookies: Vec<serde_json::Value>) -> StorageResult<()> {
        let Some(mut p) = self.load(name)? else {
            return Ok(());
        };
        if p.cookies == cookies {
            return Ok(());
        }
        p.cookies = cookies;
        self.write(&p, now_ms())
    }

    /// Remove profile `name`; it goes to history like a save.
    pub fn remove(&self, name: &str) -> StorageResult<()> {
        let name = check_name(name)?;
        let name = name.as_str();
        if let Some(prev) = self.load(name)? {
            self.push_history(&prev, now_ms())?;
        }
        self.kv.delete(ENV_PROFILES_TABLE, name.as_bytes())?;
        self.kv.delete(
            ENV_META_TABLE,
            format!("{META_SAVED_PREFIX}{name}").as_bytes(),
        )?;
        bump();
        Ok(())
    }

    fn push_history(&self, prev: &EnvProfile, now: u64) -> StorageResult<()> {
        let mut entries = self.history(&prev.name)?;
        // Strictly increasing keys, even within one millisecond.
        let ms = entries
            .iter()
            .map(|e| e.saved_ms + 1)
            .max()
            .map_or(now, |next| next.max(now));
        let id = format!("{}/{ms}", prev.name);
        let bytes = serde_json::to_vec(prev).map_err(|e| e.to_string())?;
        self.kv.put(ENV_HISTORY_TABLE, id.as_bytes(), &bytes)?;
        entries.insert(
            0,
            EnvHistoryEntry {
                id,
                saved_ms: ms,
                profile: EnvProfile::default(),
            },
        );
        entries.sort_by_key(|e| std::cmp::Reverse(e.saved_ms));
        for old in entries.iter().skip(ENV_HISTORY_KEEP) {
            self.kv.delete(ENV_HISTORY_TABLE, old.id.as_bytes())?;
        }
        Ok(())
    }

    /// Previous versions of `name`, newest first.
    pub fn history(&self, name: &str) -> StorageResult<Vec<EnvHistoryEntry>> {
        let name = check_name(name)?;
        let prefix = format!("{name}/");
        let mut out = Vec::new();
        for (k, v) in self.kv.iter(ENV_HISTORY_TABLE, 0, usize::MAX)? {
            let Ok(key) = String::from_utf8(k) else {
                continue;
            };
            let Some(ms) = key
                .strip_prefix(&prefix)
                .and_then(|rest| rest.parse::<u64>().ok())
            else {
                continue;
            };
            let Ok(profile) = serde_json::from_slice::<EnvProfile>(&v) else {
                continue;
            };
            out.push(EnvHistoryEntry {
                id: key,
                saved_ms: ms,
                profile,
            });
        }
        out.sort_by_key(|e| std::cmp::Reverse(e.saved_ms));
        Ok(out)
    }

    /// Make history entry `id` the current vars (both parts) of `name`
    /// (the cookie jar stays). A save, so the vars it replaces become a new entry.
    pub fn restore(&self, name: &str, id: &str) -> StorageResult<EnvProfile> {
        let name = check_name(name)?;
        let name = name.as_str();
        if !id.starts_with(&format!("{name}/")) {
            return Err(format!("history entry `{id}` does not belong to `{name}`"));
        }
        let bytes = self
            .kv
            .get(ENV_HISTORY_TABLE, id.as_bytes())?
            .ok_or_else(|| format!("no history entry `{id}`"))?;
        let old = decode(name, &bytes)?;
        let mut p = self.load(name)?.unwrap_or_else(|| EnvProfile::new(name));
        p.http = old.http;
        p.env = old.env;
        self.save(&p)?;
        Ok(p)
    }

    /// When `name` was last saved, unix ms.
    pub fn saved_ms(&self, name: &str) -> StorageResult<Option<u64>> {
        let name = normalize_profile_name(name);
        Ok(self
            .kv
            .get(
                ENV_META_TABLE,
                format!("{META_SAVED_PREFIX}{name}").as_bytes(),
            )?
            .and_then(|b| std::str::from_utf8(&b).ok()?.parse().ok()))
    }

    /// Create the empty [`DEFAULT_PROFILES`] when the table is empty.
    /// Returns the names created (none on every later call).
    pub fn seed_defaults(&self) -> StorageResult<Vec<String>> {
        if self.kv.len(ENV_PROFILES_TABLE)? > 0 {
            return Ok(Vec::new());
        }
        let mut made = Vec::new();
        for n in DEFAULT_PROFILES {
            self.save(&EnvProfile::new_seeded(n))?;
            made.push(n.to_string());
        }
        // Seeded with the cloud keys already: no later top-up needed.
        self.kv
            .put(ENV_META_TABLE, META_CLOUD_KEYS.as_bytes(), b"seed")?;
        Ok(made)
    }

    /// Merge profiles whose names differ only by case into the lowercase
    /// one (created from the first copy when missing): keys from the other
    /// copies fill gaps, never overwrite; cookies are merged (no
    /// duplicates); their history moves under the lowercase name; the
    /// other rows (and their `saved/` meta) go. Returns one log line per
    /// merge. A store with lowercase names only is untouched.
    pub fn merge_case_duplicates(&self) -> StorageResult<Vec<String>> {
        let mut rows: Vec<(String, EnvProfile)> = Vec::new();
        for (k, v) in self.kv.iter(ENV_PROFILES_TABLE, 0, usize::MAX)? {
            let key = String::from_utf8_lossy(&k).into_owned();
            match serde_json::from_slice::<EnvProfile>(&v) {
                Ok(p) => rows.push((key, p)),
                Err(_) => continue,
            }
        }
        let odd: Vec<&(String, EnvProfile)> = rows
            .iter()
            .filter(|(k, _)| normalize_profile_name(k) != *k)
            .collect();
        if odd.is_empty() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        let mut groups: std::collections::BTreeMap<String, Vec<&(String, EnvProfile)>> =
            Default::default();
        for r in odd {
            groups
                .entry(normalize_profile_name(&r.0))
                .or_default()
                .push(r);
        }
        let history: Vec<(Vec<u8>, Vec<u8>)> = self.kv.iter(ENV_HISTORY_TABLE, 0, usize::MAX)?;
        for (lower, copies) in groups {
            if !is_valid_profile_name(&lower) {
                continue;
            }
            let existing = rows
                .iter()
                .find(|(k, _)| *k == lower)
                .map(|(_, p)| p.clone());
            let created = existing.is_none();
            let mut target = existing.unwrap_or_else(|| EnvProfile::new(&lower));
            let mut filled = 0usize;
            for (_, copy) in &copies {
                for s in Section::ALL {
                    for v in copy.vars(s) {
                        if target.get(s, &v.key).is_none() {
                            target.vars_mut(s).push(v.clone());
                            filled += 1;
                        }
                    }
                }
                for c in &copy.cookies {
                    if !target.cookies.contains(c) {
                        target.cookies.push(c.clone());
                    }
                }
            }
            target.name = lower.clone();
            self.write(&target, now_ms())?;
            for (key, _) in &copies {
                let prefix = format!("{key}/");
                for (hk, hv) in &history {
                    let Ok(hkey) = std::str::from_utf8(hk) else {
                        continue;
                    };
                    if let Some(ms) = hkey.strip_prefix(&prefix) {
                        let moved = match serde_json::from_slice::<EnvProfile>(hv) {
                            Ok(mut p) => {
                                p.name = lower.clone();
                                serde_json::to_vec(&p).map_err(|e| e.to_string())?
                            }
                            Err(_) => hv.clone(),
                        };
                        self.kv.put(
                            ENV_HISTORY_TABLE,
                            format!("{lower}/{ms}").as_bytes(),
                            &moved,
                        )?;
                        self.kv.delete(ENV_HISTORY_TABLE, hk)?;
                    }
                }
                self.kv.delete(ENV_PROFILES_TABLE, key.as_bytes())?;
                self.kv.delete(
                    ENV_META_TABLE,
                    format!("{META_SAVED_PREFIX}{key}").as_bytes(),
                )?;
            }
            let names: Vec<String> = copies.iter().map(|(k, _)| format!("`{k}`")).collect();
            out.push(format!(
                "profiles: merged {} into `{lower}`{} ({filled} key(s) filled in)",
                names.join(", "),
                if created { " (new)" } else { "" }
            ));
        }
        bump();
        Ok(out)
    }

    /// Once: give every profile the empty [`CLOUD_SEED_KEYS`] its `env`
    /// part lacks (never touching a value). Marked done in `env/meta`, so
    /// a key the user later deletes stays deleted; a store that ran an
    /// earlier generation gets only the keys added since (v2:
    /// `CLOUD_LOGIN_URL`; v3: `S3_BUCKETS`, `DYNAMODB_TABLES`), once. The
    /// v4 marker (the v3.29 `ADAPT_*` keys) is set without adding them.
    /// Returns how many profiles got keys.
    pub fn seed_cloud_keys(&self) -> StorageResult<usize> {
        let done = |m: &str| -> StorageResult<bool> {
            Ok(self.kv.get(ENV_META_TABLE, m.as_bytes())?.is_some())
        };
        let (v1, v2, v3, v4) = (
            done(META_CLOUD_KEYS)?,
            done(META_CLOUD_KEYS_V2)?,
            done(META_CLOUD_KEYS_V3)?,
            done(META_CLOUD_KEYS_V4)?,
        );
        if v1 && v2 && v3 && v4 {
            return Ok(0);
        }
        // Before v1: every seed key. After it: only the later ones.
        let keys: Vec<&str> = if v1 {
            let mut k = Vec::new();
            if !v2 {
                k.extend_from_slice(CLOUD_KEYS_V2);
            }
            if !v3 {
                k.extend_from_slice(CLOUD_KEYS_V3);
            }
            k
        } else {
            CLOUD_SEED_KEYS.to_vec()
        };
        let mut n = 0;
        for mut p in self.load_all()? {
            if p.ensure_keys(&keys) > 0 {
                // Not a history version: nothing the user had changed.
                self.write(&p, now_ms())?;
                n += 1;
            }
        }
        for m in [
            META_CLOUD_KEYS,
            META_CLOUD_KEYS_V2,
            META_CLOUD_KEYS_V3,
            META_CLOUD_KEYS_V4,
        ] {
            self.kv.put(
                ENV_META_TABLE,
                m.as_bytes(),
                now_ms().to_string().as_bytes(),
            )?;
        }
        Ok(n)
    }

    /// Once (`cloud_keys_v5`): drop the seven `ADAPT_*` keys the v3.29
    /// seed added ([`CLOUD_KEYS_V4`]) from every profile's `env` part
    /// where the value is empty; a set one is never touched (an
    /// `ADAPT_<ROLE>_TABLE` is still an override). Not a history version.
    /// Returns how many profiles lost keys.
    pub fn unseed_adapt_keys(&self) -> StorageResult<usize> {
        if self
            .kv
            .get(ENV_META_TABLE, META_CLOUD_KEYS_V5.as_bytes())?
            .is_some()
        {
            return Ok(0);
        }
        let mut n = 0;
        for mut p in self.load_all()? {
            let mut gone = false;
            for k in CLOUD_KEYS_V4 {
                let empty = p.get(Section::Env, k).is_some_and(|v| v.value.is_empty());
                if empty {
                    gone |= p.remove(Section::Env, k);
                }
            }
            if gone {
                self.write(&p, now_ms())?;
                n += 1;
            }
        }
        self.kv.put(
            ENV_META_TABLE,
            META_CLOUD_KEYS_V5.as_bytes(),
            now_ms().to_string().as_bytes(),
        )?;
        Ok(n)
    }

    /// Once: drop the empty `VALKEY_URL` that v3.18 seeded into profiles'
    /// `env` part (Valkey connections are UI-managed now). Only an empty
    /// value goes; a set one is never touched. Marked done in `env/meta`.
    /// Returns how many profiles lost the key.
    pub fn unseed_valkey_url(&self) -> StorageResult<usize> {
        if self
            .kv
            .get(ENV_META_TABLE, META_VALKEY_UNSEEDED.as_bytes())?
            .is_some()
        {
            return Ok(0);
        }
        let mut n = 0;
        for mut p in self.load_all()? {
            let empty = p
                .get(Section::Env, "VALKEY_URL")
                .is_some_and(|v| v.value.is_empty());
            if empty && p.remove(Section::Env, "VALKEY_URL") {
                // Not a history version: the user never set it.
                self.write(&p, now_ms())?;
                n += 1;
            }
        }
        self.kv.put(
            ENV_META_TABLE,
            META_VALKEY_UNSEEDED.as_bytes(),
            now_ms().to_string().as_bytes(),
        )?;
        Ok(n)
    }

    /// Once: fold every profile whose name has a [`template_base`]
    /// (`sandbox.example`, which a v3.18.0 Bruno import created) into its
    /// base profile: the base (created seeded when missing) gets each
    /// `http` key it lacks - empty values included, secrets as stored,
    /// nothing overwritten - saved as a real history version, then the
    /// template profile is removed. A base that is not a valid profile
    /// name leaves the row alone. Marked done in `env/meta`. Returns one
    /// log line per profile.
    pub fn fold_example_profiles(&self) -> StorageResult<Vec<String>> {
        if self
            .kv
            .get(ENV_META_TABLE, META_EXAMPLES_FOLDED.as_bytes())?
            .is_some()
        {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for ex in self.load_all()? {
            let Some(base) = template_base(&ex.name) else {
                continue;
            };
            if !is_valid_profile_name(&base) {
                out.push(format!(
                    "profiles: left {} alone: `{base}` is not a valid profile name",
                    ex.name
                ));
                continue;
            }
            let mut target = self
                .load(&base)?
                .unwrap_or_else(|| EnvProfile::new_seeded(&base));
            let mut added = 0usize;
            for v in ex.vars(Section::Http) {
                if target.get(Section::Http, &v.key).is_none() {
                    target.vars_mut(Section::Http).push(v.clone());
                    added += 1;
                }
            }
            self.save(&target)?;
            self.remove(&ex.name)?;
            out.push(format!(
                "profiles: folded {} into {base} (+{added} http keys), removed",
                ex.name
            ));
        }
        self.kv.put(
            ENV_META_TABLE,
            META_EXAMPLES_FOLDED.as_bytes(),
            now_ms().to_string().as_bytes(),
        )?;
        Ok(out)
    }

    /// One-time move of the HTTP tab's `http/envs` rows into profiles' `http`
    /// part: a same-named profile gets the HTTP vars merged in (the HTTP
    /// value wins a conflict, reported), any other env becomes a new
    /// profile. Keys that look like secrets are flagged. `env/meta`
    /// `http_migrated` marks the move done; [`EnvStore::remove_legacy_http_envs`]
    /// then deletes the old rows.
    pub fn migrate_http_envs(&self) -> StorageResult<MigrationReport> {
        let mut r = MigrationReport::default();
        if self
            .kv
            .get(ENV_META_TABLE, META_HTTP_MIGRATED.as_bytes())?
            .is_some()
        {
            r.skipped = true;
            return Ok(r);
        }
        for (k, v) in self.kv.iter(HTTP_ENVS_TABLE, 0, usize::MAX)? {
            let row_key = String::from_utf8_lossy(&k).into_owned();
            let json: serde_json::Value = match serde_json::from_slice(&v) {
                Ok(j) => j,
                Err(e) => {
                    r.errors.push(format!("http/envs `{row_key}`: {e}"));
                    continue;
                }
            };
            let name = json
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or(&row_key)
                .to_string();
            if !is_valid_profile_name(&name) {
                r.errors
                    .push(format!("http env `{name}`: not a usable profile name"));
                continue;
            }
            let mut pairs: Vec<(String, String)> = Vec::new();
            match json.get("vars") {
                Some(serde_json::Value::Array(items)) => {
                    for it in items {
                        let key = it.get("key").and_then(|x| x.as_str()).unwrap_or("");
                        let val = it.get("value").and_then(|x| x.as_str()).unwrap_or("");
                        if key.is_empty() {
                            continue;
                        }
                        if it.get("enabled").and_then(|x| x.as_bool()) == Some(false) {
                            r.disabled.push((name.clone(), key.to_string()));
                            continue;
                        }
                        pairs.push((key.to_string(), val.to_string()));
                    }
                }
                // The oldest shape: `vars` as a map.
                Some(serde_json::Value::Object(map)) => {
                    for (key, val) in map {
                        pairs.push((key.clone(), val.as_str().unwrap_or_default().to_string()));
                    }
                }
                _ => {}
            }
            let cookies = json
                .get("cookies")
                .and_then(|c| c.as_array())
                .cloned()
                .unwrap_or_default();
            let existing = self.load(&name)?;
            let merged = existing.is_some();
            let mut p = existing.unwrap_or_else(|| EnvProfile::new(&name));
            for (key, val) in &pairs {
                if let Some(old) = p.get(Section::Http, key)
                    && old.value != *val
                {
                    r.conflicts.push((name.clone(), key.clone()));
                }
                p.set(Section::Http, key, val);
            }
            p.cookies.extend(cookies);
            self.save(&p)?;
            if merged {
                r.merged.push(name);
            } else {
                r.added.push(name);
            }
        }
        let marker = serde_json::json!({
            "at": now_ms(),
            "profiles": r.merged.iter().chain(&r.added).collect::<Vec<_>>(),
        });
        self.kv.put(
            ENV_META_TABLE,
            META_HTTP_MIGRATED.as_bytes(),
            marker.to_string().as_bytes(),
        )?;
        Ok(r)
    }

    /// Startup work: merge names that differ only by case, seed the
    /// defaults, add the cloud keys once, migrate the HTTP envs once, then
    /// delete the migrated `http/envs` rows. Returns the log lines.
    pub fn prepare(&self) -> Vec<String> {
        let mut out = Vec::new();
        match self.merge_case_duplicates() {
            Ok(lines) => out.extend(lines),
            Err(e) => out.push(format!("profiles: case merge failed: {e}")),
        }
        match self.seed_defaults() {
            Ok(made) if !made.is_empty() => {
                out.push(format!("profiles: seeded {}", made.join(", ")))
            }
            Ok(_) => {}
            Err(e) => out.push(format!("profiles: seed failed: {e}")),
        }
        match self.fold_example_profiles() {
            Ok(lines) => out.extend(lines),
            Err(e) => out.push(format!("profiles: folding example profiles failed: {e}")),
        }
        match self.seed_cloud_keys() {
            Ok(0) => {}
            Ok(n) => out.push(format!(
                "profiles: added the empty cloud keys to {n} profile(s)"
            )),
            Err(e) => out.push(format!("profiles: cloud keys failed: {e}")),
        }
        match self.unseed_adapt_keys() {
            Ok(0) => {}
            Ok(n) => out.push(format!(
                "profiles: removed the empty ADAPT_* keys from {n} profile(s)"
            )),
            Err(e) => out.push(format!("profiles: ADAPT_* cleanup failed: {e}")),
        }
        match self.unseed_valkey_url() {
            Ok(0) => {}
            Ok(n) => out.push(format!(
                "profiles: removed the empty VALKEY_URL from {n} profile(s)"
            )),
            Err(e) => out.push(format!("profiles: VALKEY_URL cleanup failed: {e}")),
        }
        match self.migrate_http_envs() {
            Ok(r) => out.extend(r.log_lines()),
            Err(e) => {
                // Never delete rows that were not merged.
                out.push(format!("profiles: HTTP env migration failed: {e}"));
                return out;
            }
        }
        match self.remove_legacy_http_envs() {
            Ok(0) => {}
            Ok(n) => out.push(format!("removed {n} legacy http env rows")),
            Err(e) => out.push(format!(
                "profiles: removing legacy http env rows failed: {e}"
            )),
        }
        out
    }

    /// Delete every `http/envs` row once the migration marker is set (the
    /// profiles and their history hold the data now). Returns how many
    /// went; `0` before the migration ran, and on every later call.
    pub fn remove_legacy_http_envs(&self) -> StorageResult<usize> {
        if self
            .kv
            .get(ENV_META_TABLE, META_HTTP_MIGRATED.as_bytes())?
            .is_none()
        {
            return Ok(0);
        }
        let keys: Vec<Vec<u8>> = self
            .kv
            .iter(HTTP_ENVS_TABLE, 0, usize::MAX)?
            .into_iter()
            .map(|(k, _)| k)
            .collect();
        for k in &keys {
            self.kv.delete(HTTP_ENVS_TABLE, k)?;
        }
        Ok(keys.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config_store::tests::MemKv;
    use std::sync::Arc;

    fn mem() -> (EnvStore, KvHandle) {
        let kv: KvHandle = Arc::new(MemKv::default());
        (EnvStore::new(kv.clone()), kv)
    }

    /// Plan test 10 (seed): the five profiles, in order - and seeding
    /// again does nothing.
    #[test]
    fn seed_has_the_five_profiles_and_is_idempotent() {
        let (s, _) = mem();
        assert_eq!(s.seed_defaults().unwrap().len(), 5);
        assert_eq!(s.list().unwrap(), DEFAULT_PROFILES);
        assert!(
            s.seed_defaults().unwrap().is_empty(),
            "second seed is a no-op"
        );
        let mut dev = s.load("dev").unwrap().unwrap();
        dev.set(Section::Http, "A", "1");
        s.save(&dev).unwrap();
        s.remove("sandbox").unwrap();
        assert!(s.seed_defaults().unwrap().is_empty());
        assert_eq!(s.list().unwrap(), ["local", "dev", "qa", "prod"]);
        assert_eq!(s.load("dev").unwrap().unwrap().http.len(), 1, "untouched");
        assert!(s.prepare().is_empty(), "a warm start logs nothing");
    }

    /// Plan test 10 (migration): same-named envs merge (HTTP wins a
    /// conflict, flagged), others become profiles, the old rows stay,
    /// and it runs once.
    #[test]
    fn http_migration_merges_flags_conflicts_and_runs_once() {
        let (s, kv) = mem();
        s.seed_defaults().unwrap();
        let mut dev = s.load("dev").unwrap().unwrap();
        dev.set(Section::Http, "BASE_URL", "http://old");
        dev.set(Section::Http, "KEEP", "k");
        s.save(&dev).unwrap();
        let http_dev = serde_json::json!({
            "name": "dev",
            "vars": [
                {"key": "BASE_URL", "value": "http://dev.example", "enabled": true},
                {"key": "API_TOKEN", "value": "t0k", "enabled": true},
                {"key": "OFF", "value": "x", "enabled": false},
            ],
            "cookies": [{"name": "sid", "value": "1"}],
        });
        let http_stage = serde_json::json!({"name": "staging", "vars": {"HOST": "stage"}});
        kv.put(HTTP_ENVS_TABLE, b"dev", http_dev.to_string().as_bytes())
            .unwrap();
        kv.put(
            HTTP_ENVS_TABLE,
            b"staging",
            http_stage.to_string().as_bytes(),
        )
        .unwrap();

        let r = s.migrate_http_envs().unwrap();
        assert!(!r.skipped);
        assert_eq!(r.merged, ["dev"]);
        assert_eq!(r.added, ["staging"]);
        assert_eq!(r.conflicts, [("dev".to_string(), "BASE_URL".to_string())]);
        assert_eq!(r.disabled, [("dev".to_string(), "OFF".to_string())]);
        assert!(
            r.log_lines()
                .iter()
                .any(|l| l.contains("conflict") && l.contains("BASE_URL")),
            "the conflict is logged: {:?}",
            r.log_lines()
        );

        let dev = s.load("dev").unwrap().unwrap();
        let h = Section::Http;
        assert_eq!(dev.get(h, "BASE_URL").unwrap().value, "http://dev.example");
        assert_eq!(dev.get(h, "KEEP").unwrap().value, "k");
        assert!(dev.get(h, "API_TOKEN").unwrap().secret, "flagged by name");
        assert!(!dev.get(h, "BASE_URL").unwrap().secret);
        assert!(dev.get(h, "OFF").is_none());
        assert!(
            dev.env.iter().all(|v| v.value.is_empty()),
            "HTTP envs land in the http part (the env part holds only the empty cloud keys)"
        );
        assert_eq!(dev.cookies.len(), 1);
        assert_eq!(
            s.load("staging")
                .unwrap()
                .unwrap()
                .get(Section::Http, "HOST")
                .unwrap()
                .value,
            "stage"
        );
        assert_eq!(
            kv.len(HTTP_ENVS_TABLE).unwrap(),
            2,
            "old rows left in place"
        );
        assert!(
            kv.get(ENV_META_TABLE, META_HTTP_MIGRATED.as_bytes())
                .unwrap()
                .is_some()
        );

        // Once only - even if the old rows change.
        kv.put(HTTP_ENVS_TABLE, b"late", br#"{"name":"late"}"#)
            .unwrap();
        assert!(s.migrate_http_envs().unwrap().skipped);
        assert!(s.load("late").unwrap().is_none());
    }

    /// The legacy `http/envs` rows go once merged: `prepare` deletes them
    /// (logging the count), and a second `prepare` is a no-op. Before the
    /// migration marker nothing is deleted.
    fn http(p: &EnvProfile, k: &str) -> Option<(String, bool)> {
        p.get(Section::Http, k).map(|v| (v.value.clone(), v.secret))
    }

    /// A v3.18.0 Bruno import left `sandbox.example` next to `sandbox`:
    /// `prepare` folds the keys the base lacks into it (never
    /// overwriting, secrets kept), removes the template profile, marks it
    /// done, and a second `prepare` does nothing.
    #[test]
    fn prepare_folds_example_profiles_into_their_base_once() {
        let (s, kv) = mem();
        s.seed_defaults().unwrap();
        let mut base = EnvProfile::new("sandbox");
        base.set(Section::Http, "A", "1");
        s.save(&base).unwrap();
        let mut ex = EnvProfile::new("sandbox.example");
        ex.set(Section::Http, "A", "2");
        ex.set(Section::Http, "B", "");
        ex.set(Section::Http, "C", "secret");
        ex.vars_mut(Section::Http).last_mut().unwrap().secret = true;
        s.save(&ex).unwrap();
        let h0 = s.history("sandbox").unwrap().len();

        let log = s.prepare();
        assert!(
            log.iter()
                .any(|l| l
                    == "profiles: folded sandbox.example into sandbox (+2 http keys), removed"),
            "{log:?}"
        );
        let got = s.load("sandbox").unwrap().unwrap();
        assert_eq!(
            http(&got, "A"),
            Some(("1".into(), false)),
            "never overwritten"
        );
        assert_eq!(http(&got, "B"), Some((String::new(), false)), "empty kept");
        assert_eq!(
            http(&got, "C"),
            Some(("secret".into(), true)),
            "secret as stored"
        );
        assert!(s.load("sandbox.example").unwrap().is_none(), "removed");
        assert_eq!(
            s.history("sandbox").unwrap().len(),
            h0 + 1,
            "a real version"
        );
        assert!(
            kv.get(ENV_META_TABLE, META_EXAMPLES_FOLDED.as_bytes())
                .unwrap()
                .is_some()
        );

        // Once: a template profile saved afterwards stays.
        s.save(&ex).unwrap();
        let log = s.prepare();
        assert!(!log.iter().any(|l| l.contains("folded")), "{log:?}");
        assert!(s.load("sandbox.example").unwrap().is_some());
    }

    /// A missing base is created (seeded); an invalid base name leaves
    /// the row and says why.
    #[test]
    fn folding_creates_a_missing_base_and_skips_an_invalid_one() {
        let (s, kv) = mem();
        s.seed_defaults().unwrap();
        let mut ex = EnvProfile::new("svc-example");
        ex.set(Section::Http, "URL", "http://x");
        s.save(&ex).unwrap();
        // `x y.example` cannot be saved through `save`: write the row
        // the way an old build could have.
        let bad = EnvProfile::new("x y.example");
        kv.put(
            ENV_PROFILES_TABLE,
            b"x y.example",
            &serde_json::to_vec(&bad).unwrap(),
        )
        .unwrap();
        let log = s.fold_example_profiles().unwrap();
        assert!(
            log.iter()
                .any(|l| l == "profiles: folded svc-example into svc (+1 http keys), removed"),
            "{log:?}"
        );
        let svc = s.load("svc").unwrap().expect("created");
        assert_eq!(http(&svc, "URL"), Some(("http://x".into(), false)));
        assert!(
            svc.get(Section::Env, CLOUD_SEED_KEYS[0]).is_some(),
            "created seeded"
        );
        assert!(
            log.iter().any(|l| l.contains("left x y.example alone")),
            "{log:?}"
        );
        assert!(
            kv.get(ENV_PROFILES_TABLE, b"x y.example")
                .unwrap()
                .is_some(),
            "the row stays"
        );
    }

    #[test]
    fn prepare_removes_the_legacy_http_rows_once() {
        let (s, kv) = mem();
        let row = serde_json::json!({"name": "dev", "vars": [{"key": "A", "value": "1"}]});
        kv.put(HTTP_ENVS_TABLE, b"dev", row.to_string().as_bytes())
            .unwrap();
        kv.put(HTTP_ENVS_TABLE, b"qa", br#"{"name":"qa"}"#).unwrap();
        assert_eq!(s.remove_legacy_http_envs().unwrap(), 0, "not migrated yet");
        assert_eq!(kv.len(HTTP_ENVS_TABLE).unwrap(), 2);

        let log = s.prepare();
        assert!(
            log.iter().any(|l| l == "removed 2 legacy http env rows"),
            "{log:?}"
        );
        assert_eq!(kv.len(HTTP_ENVS_TABLE).unwrap(), 0, "rows gone");
        assert_eq!(
            s.load("dev")
                .unwrap()
                .unwrap()
                .get(Section::Http, "A")
                .unwrap()
                .value,
            "1",
            "the data lives in the profile"
        );
        // `generation()` is process-wide and other tests bump it in
        // parallel, so check the store itself rather than the counter.
        let rows_before = kv.iter(ENV_PROFILES_TABLE, 0, usize::MAX).unwrap().len();
        let saved_before = s.saved_ms("dev");
        assert!(s.prepare().is_empty(), "second prepare is a no-op");
        assert_eq!(kv.iter(ENV_PROFILES_TABLE, 0, usize::MAX).unwrap().len(), rows_before);
        assert_eq!(s.saved_ms("dev"), saved_before, "and writes nothing");

        // A marker already set from an earlier version: the rows left
        // behind then are removed on this run.
        let (s2, kv2) = mem();
        kv2.put(ENV_META_TABLE, META_HTTP_MIGRATED.as_bytes(), b"{}")
            .unwrap();
        kv2.put(HTTP_ENVS_TABLE, b"old", br#"{"name":"old"}"#)
            .unwrap();
        let log = s2.prepare();
        assert!(
            log.iter().any(|l| l == "removed 1 legacy http env rows"),
            "{log:?}"
        );
        assert_eq!(kv2.len(HTTP_ENVS_TABLE).unwrap(), 0);
    }

    /// Names are case-insensitive: `QA` saves, loads and removes `qa`,
    /// and an import of `QA` into an existing `qa` merges into it.
    #[test]
    fn names_are_case_insensitive() {
        let (s, kv) = mem();
        let mut qa = EnvProfile::new("qa");
        qa.set(Section::Http, "BASE", "http://qa");
        s.save(&qa).unwrap();
        let mut up = s.load("QA").unwrap().expect("QA finds qa");
        assert_eq!(up.name, "qa");
        up.set(Section::Http, "TOKEN", "t");
        s.save(&EnvProfile {
            name: "Qa".into(),
            ..up
        })
        .unwrap();
        assert_eq!(s.list().unwrap(), ["qa"], "one profile, stored lowercase");
        assert_eq!(kv.len(ENV_PROFILES_TABLE).unwrap(), 1);
        assert_eq!(s.load("qa").unwrap().unwrap().http.len(), 2);
        assert_eq!(s.history("QA").unwrap().len(), 1);
        assert!(s.saved_ms("QA").unwrap().is_some());
        assert_eq!(EnvProfile::new(" Dev ").name, "dev");
        s.remove("QA").unwrap();
        assert!(s.list().unwrap().is_empty());
    }

    /// Startup merge: `QA` and `qa` become `qa` - the uppercase copy's
    /// keys fill gaps but never overwrite, cookies merge, its history
    /// moves, the row goes, one log line; a second run does nothing.
    #[test]
    fn prepare_merges_profiles_that_differ_only_by_case() {
        let (s, kv) = mem();
        let mut qa = EnvProfile::new("qa");
        qa.set(Section::Http, "BASE", "http://lower");
        qa.cookies.push(serde_json::json!({"name": "a"}));
        s.save(&qa).unwrap();
        // Rows an older version wrote with uppercase names.
        let mut upper = EnvProfile {
            name: "QA".into(),
            ..EnvProfile::default()
        };
        upper.set(Section::Http, "BASE", "http://upper");
        upper.set(Section::Http, "EXTRA", "x");
        upper.set(Section::Env, "RUST_LOG", "debug");
        upper.cookies.push(serde_json::json!({"name": "a"}));
        upper.cookies.push(serde_json::json!({"name": "b"}));
        kv.put(
            ENV_PROFILES_TABLE,
            b"QA",
            &serde_json::to_vec(&upper).unwrap(),
        )
        .unwrap();
        kv.put(
            ENV_HISTORY_TABLE,
            b"QA/5",
            &serde_json::to_vec(&upper).unwrap(),
        )
        .unwrap();
        kv.put(ENV_META_TABLE, b"saved/QA", b"5").unwrap();
        let only_upper = EnvProfile {
            name: "Stage".into(),
            http: vec![EnvVar::new("H", "1")],
            ..EnvProfile::default()
        };
        kv.put(
            ENV_PROFILES_TABLE,
            b"Stage",
            &serde_json::to_vec(&only_upper).unwrap(),
        )
        .unwrap();

        let log = s.prepare();
        let merges: Vec<&String> = log.iter().filter(|l| l.contains("merged")).collect();
        assert_eq!(merges.len(), 2, "{log:?}");
        assert!(
            log.iter()
                .any(|l| l == "profiles: merged `QA` into `qa` (2 key(s) filled in)"),
            "{log:?}"
        );
        assert!(
            log.iter().any(|l| l.contains("`Stage` into `stage` (new)")),
            "{log:?}"
        );
        let qa = s.load("qa").unwrap().unwrap();
        assert_eq!(
            qa.get(Section::Http, "BASE").unwrap().value,
            "http://lower",
            "never overwritten"
        );
        assert_eq!(
            qa.get(Section::Http, "EXTRA").unwrap().value,
            "x",
            "gaps filled"
        );
        assert_eq!(qa.get(Section::Env, "RUST_LOG").unwrap().value, "debug");
        assert_eq!(qa.cookies.len(), 2, "cookies merged without duplicates");
        assert!(
            kv.get(ENV_PROFILES_TABLE, b"QA").unwrap().is_none(),
            "the uppercase row went"
        );
        assert!(kv.get(ENV_META_TABLE, b"saved/QA").unwrap().is_none());
        assert!(
            s.history("qa").unwrap().iter().any(|h| h.id == "qa/5"),
            "its history moved"
        );
        assert!(kv.get(ENV_HISTORY_TABLE, b"QA/5").unwrap().is_none());
        assert_eq!(
            s.load("stage")
                .unwrap()
                .unwrap()
                .get(Section::Http, "H")
                .unwrap()
                .value,
            "1"
        );
        let names = s.list().unwrap();
        assert!(names.iter().all(|n| *n == n.to_lowercase()), "{names:?}");
        assert!(
            s.prepare().iter().all(|l| !l.contains("merged")),
            "a second run does nothing"
        );
    }

    /// The v3.18 seed's empty `VALKEY_URL` goes, once; a set one stays,
    /// and so does one added (empty) after the cleanup ran.
    #[test]
    fn the_empty_seeded_valkey_url_is_removed_once_and_a_set_one_kept() {
        let (s, _) = mem();
        let mut dev = EnvProfile::new("dev");
        dev.set(Section::Env, "AWS_REGION", "eu-west-1");
        dev.set(Section::Env, "VALKEY_URL", "");
        s.save(&dev).unwrap();
        let mut qa = EnvProfile::new("qa");
        qa.set(Section::Env, "VALKEY_URL", "redis://cache.invalid:6379");
        s.save(&qa).unwrap();
        assert_eq!(s.unseed_valkey_url().unwrap(), 1);
        let dev = s.load("dev").unwrap().unwrap();
        assert!(dev.get(Section::Env, "VALKEY_URL").is_none());
        assert_eq!(
            dev.get(Section::Env, "AWS_REGION").unwrap().value,
            "eu-west-1"
        );
        assert!(
            s.history("dev").unwrap().is_empty(),
            "not a history version"
        );
        let qa = s.load("qa").unwrap().unwrap();
        assert_eq!(
            qa.get(Section::Env, "VALKEY_URL").unwrap().value,
            "redis://cache.invalid:6379",
            "a set value is never touched"
        );
        // Once: an empty one added later stays.
        let mut dev = dev;
        dev.set(Section::Env, "VALKEY_URL", "");
        s.save(&dev).unwrap();
        assert_eq!(s.unseed_valkey_url().unwrap(), 0);
        assert!(
            s.load("dev")
                .unwrap()
                .unwrap()
                .get(Section::Env, "VALKEY_URL")
                .is_some()
        );
        // A fresh store never had it.
        let (s, _) = mem();
        s.prepare();
        let local = s.load("local").unwrap().unwrap();
        assert!(local.get(Section::Env, "VALKEY_URL").is_none());
        assert!(local.get(Section::Env, "AWS_REGION").is_some());
    }

    /// The cloud keys: seeded profiles carry them (empty, the password
    /// one secret), existing profiles get the missing ones once - values
    /// untouched - and an empty seeded key is no child env (inherit).
    #[test]
    fn cloud_keys_are_seeded_and_added_once() {
        let (s, _) = mem();
        s.seed_defaults().unwrap();
        let local = s.load("local").unwrap().unwrap();
        for k in CLOUD_SEED_KEYS {
            let v = local.get(Section::Env, k).unwrap_or_else(|| panic!("{k}"));
            assert!(v.value.is_empty(), "{k}");
        }
        assert!(local.get(Section::Env, "CLOUD_PASSWORD").unwrap().secret);
        assert!(
            local.child_env().is_empty(),
            "placeholders are not exported"
        );
        assert_eq!(s.seed_cloud_keys().unwrap(), 0, "the seed marked it done");

        // A store from before: the keys arrive once, values kept.
        let (s, _) = mem();
        let mut dev = EnvProfile::new("dev");
        dev.set(Section::Env, "AWS_REGION", "eu-west-1");
        dev.set(Section::Http, "CLOUD_USER", "me");
        s.save(&dev).unwrap();
        assert_eq!(s.seed_cloud_keys().unwrap(), 1);
        let dev = s.load("dev").unwrap().unwrap();
        assert_eq!(
            dev.get(Section::Env, "AWS_REGION").unwrap().value,
            "eu-west-1"
        );
        assert!(
            dev.get(Section::Env, "CLOUD_USER").is_none(),
            "set in http: not added"
        );
        assert!(
            dev.get(Section::Env, "VALKEY_URL").is_none(),
            "Valkey is no seeded key"
        );
        assert!(
            dev.get(Section::Env, "CLOUD_LOGIN_CMD")
                .unwrap()
                .value
                .is_empty()
        );
        assert_eq!(
            dev.child_env(),
            [("AWS_REGION".to_string(), "eu-west-1".to_string())]
        );
        assert!(
            s.history("dev").unwrap().is_empty(),
            "not a history version"
        );
        let mut dev = dev;
        dev.remove(Section::Env, "CLOUD_ROLE");
        s.save(&dev).unwrap();
        assert_eq!(
            s.seed_cloud_keys().unwrap(),
            0,
            "once: a deleted key stays deleted"
        );
        assert!(
            s.load("dev")
                .unwrap()
                .unwrap()
                .get(Section::Env, "CLOUD_ROLE")
                .is_none()
        );
    }

    /// A store that ran the v1 seed (before `CLOUD_LOGIN_URL`) gets the
    /// new key once - empty, values untouched, a deleted v1 key not
    /// brought back, a key set in the http part not added.
    #[test]
    fn the_login_url_key_reaches_profiles_seeded_before_it() {
        let (s, kv) = mem();
        let mut dev = EnvProfile::new("dev");
        dev.set(Section::Env, "AWS_REGION", "eu-west-1");
        dev.set(Section::Env, "CLOUD_USER", "me");
        s.save(&dev).unwrap();
        let mut qa = EnvProfile::new("qa");
        qa.set(Section::Http, "CLOUD_LOGIN_URL", "https://sso.example/idp");
        s.save(&qa).unwrap();
        // v1 already ran (CLOUD_ROLE etc. were deleted by the user since);
        // v3 and v4 too, so only the v2 key is in play here.
        for m in [META_CLOUD_KEYS, META_CLOUD_KEYS_V3, META_CLOUD_KEYS_V4] {
            kv.put(ENV_META_TABLE, m.as_bytes(), b"1").unwrap();
        }
        assert_eq!(s.seed_cloud_keys().unwrap(), 1, "dev only");
        let dev = s.load("dev").unwrap().unwrap();
        assert!(
            dev.get(Section::Env, "CLOUD_LOGIN_URL")
                .unwrap()
                .value
                .is_empty()
        );
        assert_eq!(dev.get(Section::Env, "CLOUD_USER").unwrap().value, "me");
        assert!(
            dev.get(Section::Env, "CLOUD_ROLE").is_none(),
            "v1 keys stay"
        );
        let qa = s.load("qa").unwrap().unwrap();
        assert!(qa.get(Section::Env, "CLOUD_LOGIN_URL").is_none());
        assert!(
            s.history("dev").unwrap().is_empty(),
            "not a history version"
        );
        // The VALKEY_URL marker doesn't block it, and it runs once.
        s.unseed_valkey_url().unwrap();
        assert_eq!(s.seed_cloud_keys().unwrap(), 0);
        let mut dev = dev;
        dev.remove(Section::Env, "CLOUD_LOGIN_URL");
        s.save(&dev).unwrap();
        assert_eq!(
            s.seed_cloud_keys().unwrap(),
            0,
            "a deleted key stays deleted"
        );
    }

    /// A store that ran the v1 and v2 seeds gets `S3_BUCKETS` and
    /// `DYNAMODB_TABLES` once (`cloud_keys_v3`): empty, values untouched,
    /// a deleted older key not brought back, a key set in the http part
    /// not added, and a deleted v3 key stays deleted.
    #[test]
    fn the_scoped_resource_keys_reach_profiles_seeded_before_them() {
        let (s, kv) = mem();
        let mut dev = EnvProfile::new("dev");
        dev.set(Section::Env, "AWS_REGION", "eu-west-1");
        s.save(&dev).unwrap();
        let mut qa = EnvProfile::new("qa");
        qa.set(Section::Http, "S3_BUCKETS", "logs");
        qa.set(Section::Env, "DYNAMODB_TABLES", "users");
        s.save(&qa).unwrap();
        for m in [META_CLOUD_KEYS, META_CLOUD_KEYS_V2, META_CLOUD_KEYS_V4] {
            kv.put(ENV_META_TABLE, m.as_bytes(), b"1").unwrap();
        }
        assert_eq!(s.seed_cloud_keys().unwrap(), 1, "dev only");
        let dev = s.load("dev").unwrap().unwrap();
        for k in CLOUD_KEYS_V3 {
            assert!(dev.get(Section::Env, k).unwrap().value.is_empty(), "{k}");
        }
        assert!(
            dev.get(Section::Env, "CLOUD_ROLE").is_none(),
            "older keys stay as they were"
        );
        assert!(dev.get(Section::Env, "CLOUD_LOGIN_URL").is_none());
        assert_eq!(
            dev.get(Section::Env, "AWS_REGION").unwrap().value,
            "eu-west-1"
        );
        let qa = s.load("qa").unwrap().unwrap();
        assert!(qa.get(Section::Env, "S3_BUCKETS").is_none(), "set in http");
        assert_eq!(
            qa.get(Section::Env, "DYNAMODB_TABLES").unwrap().value,
            "users"
        );
        assert!(
            s.history("dev").unwrap().is_empty(),
            "not a history version"
        );
        assert!(
            kv.get(ENV_META_TABLE, META_CLOUD_KEYS_V3.as_bytes())
                .unwrap()
                .is_some()
        );
        let mut dev = dev;
        dev.remove(Section::Env, "S3_BUCKETS");
        s.save(&dev).unwrap();
        assert_eq!(
            s.seed_cloud_keys().unwrap(),
            0,
            "a deleted key stays deleted"
        );
        assert!(
            s.load("dev")
                .unwrap()
                .unwrap()
                .get(Section::Env, "S3_BUCKETS")
                .is_none()
        );

        // A store that ran only v1: v2 and v3 keys arrive together.
        let (s, kv) = mem();
        s.save(&EnvProfile::new("dev")).unwrap();
        kv.put(ENV_META_TABLE, META_CLOUD_KEYS.as_bytes(), b"1")
            .unwrap();
        assert_eq!(s.seed_cloud_keys().unwrap(), 1);
        let dev = s.load("dev").unwrap().unwrap();
        for k in ["CLOUD_LOGIN_URL", "S3_BUCKETS", "DYNAMODB_TABLES"] {
            assert!(dev.get(Section::Env, k).is_some(), "{k}");
        }
        assert!(dev.get(Section::Env, "CLOUD_USER").is_none(), "v1 key");
    }

    /// The v3.29 Adapt keys are no longer seeded (a store that ran v1..v3
    /// gets none), and `cloud_keys_v5` removes the empty ones once: a set
    /// value stays, a key set again later stays, other keys untouched.
    #[test]
    fn the_adapt_keys_are_unseeded_once_and_a_set_one_kept() {
        assert_eq!(CLOUD_SEED_KEYS.len(), 9);
        assert!(!CLOUD_SEED_KEYS.iter().any(|k| k.starts_with("ADAPT_")));
        // A store from before v4: the seed adds no ADAPT_* key.
        let (s, kv) = mem();
        s.save(&EnvProfile::new("dev")).unwrap();
        for m in [META_CLOUD_KEYS, META_CLOUD_KEYS_V2, META_CLOUD_KEYS_V3] {
            kv.put(ENV_META_TABLE, m.as_bytes(), b"1").unwrap();
        }
        assert_eq!(s.seed_cloud_keys().unwrap(), 0);
        assert!(
            kv.get(ENV_META_TABLE, META_CLOUD_KEYS_V4.as_bytes())
                .unwrap()
                .is_some()
        );
        // A store the v3.29 seed ran on: empty ADAPT_* keys, one set.
        let (s, kv) = mem();
        let mut dev = EnvProfile::new("dev");
        dev.set(Section::Env, "AWS_REGION", "eu-west-1");
        for k in CLOUD_KEYS_V4 {
            dev.set(Section::Env, k, "");
        }
        dev.set(Section::Env, "ADAPT_PROVIDER_TABLE", "my-providers");
        s.save(&dev).unwrap();
        let mut qa = EnvProfile::new("qa");
        qa.set(Section::Env, "S3_BUCKETS", "");
        s.save(&qa).unwrap();
        let before = s.history("dev").unwrap().len();
        assert_eq!(s.unseed_adapt_keys().unwrap(), 1, "dev only");
        let dev = s.load("dev").unwrap().unwrap();
        for k in CLOUD_KEYS_V4
            .iter()
            .filter(|k| **k != "ADAPT_PROVIDER_TABLE")
        {
            assert!(dev.get(Section::Env, k).is_none(), "{k}");
        }
        assert_eq!(
            dev.get(Section::Env, "ADAPT_PROVIDER_TABLE").unwrap().value,
            "my-providers",
            "a set value is kept"
        );
        assert_eq!(
            dev.get(Section::Env, "AWS_REGION").unwrap().value,
            "eu-west-1"
        );
        let qa = s.load("qa").unwrap().unwrap();
        assert!(
            qa.get(Section::Env, "S3_BUCKETS").is_some(),
            "not an ADAPT key"
        );
        assert_eq!(
            s.history("dev").unwrap().len(),
            before,
            "not a history version"
        );
        assert!(
            kv.get(ENV_META_TABLE, META_CLOUD_KEYS_V5.as_bytes())
                .unwrap()
                .is_some()
        );
        // Once: an empty one added again later stays.
        let mut dev = dev;
        dev.set(Section::Env, "ADAPT_RBAC_TABLE", "");
        s.save(&dev).unwrap();
        assert_eq!(s.unseed_adapt_keys().unwrap(), 0);
        assert!(
            s.load("dev")
                .unwrap()
                .unwrap()
                .get(Section::Env, "ADAPT_RBAC_TABLE")
                .is_some()
        );
    }

    /// A save that changes only the `env` part is a version too.
    #[test]
    fn an_env_part_change_is_a_history_version() {
        let (s, _) = mem();
        let mut p = EnvProfile::new("dev");
        p.set(Section::Http, "A", "1");
        s.save(&p).unwrap();
        p.set(Section::Env, "RUST_LOG", "debug");
        s.save(&p).unwrap();
        let h = s.history("dev").unwrap();
        assert_eq!(h.len(), 1);
        assert!(h[0].profile.env.is_empty());
        let back = s.restore("dev", &h[0].id).unwrap();
        assert!(back.env.is_empty() && back.http.len() == 1);
    }

    #[test]
    fn save_keeps_history_restore_and_cookies() {
        let (s, _) = mem();
        let mut p = EnvProfile::new("dev");
        s.save(&p).unwrap();
        for i in 0..25 {
            p.set(Section::Env, "V", &i.to_string());
            s.save(&p).unwrap();
        }
        let h = s.history("dev").unwrap();
        assert_eq!(h.len(), ENV_HISTORY_KEEP);
        assert_eq!(h[0].profile.get(Section::Env, "V").unwrap().value, "23");
        // A cookie-only change is not a version.
        s.set_cookies("dev", vec![serde_json::json!({"name": "c"})])
            .unwrap();
        assert_eq!(s.history("dev").unwrap().len(), ENV_HISTORY_KEEP);
        assert_eq!(s.load("dev").unwrap().unwrap().cookies.len(), 1);
        let target = h
            .iter()
            .find(|e| e.profile.get(Section::Env, "V").unwrap().value == "10")
            .unwrap();
        let g = generation();
        let restored = s.restore("dev", &target.id).unwrap();
        assert!(generation() > g, "writes bump the generation");
        assert_eq!(restored.get(Section::Env, "V").unwrap().value, "10");
        assert_eq!(restored.cookies.len(), 1, "the jar stays");
        assert_eq!(
            s.history("dev").unwrap()[0]
                .profile
                .get(Section::Env, "V")
                .unwrap()
                .value,
            "24"
        );
        assert!(s.restore("qa", &target.id).is_err());
        assert!(s.save(&EnvProfile::new("../x")).is_err());
        assert!(s.saved_ms("dev").unwrap().is_some());
        s.remove("dev").unwrap();
        assert!(s.load("dev").unwrap().is_none());
    }

    /// The store over the real backend.
    #[test]
    fn round_trips_through_sqlite() {
        let dir = std::env::temp_dir().join(format!(
            "kludge-envstore-sqlite-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let db = crate::SqliteStore::open(dir.join("kludge.db")).unwrap();
        let s = EnvStore::new(Arc::new(db));
        assert!(!s.prepare().is_empty(), "first start seeds");
        let mut p = s.load("local").unwrap().unwrap();
        p.set(Section::Env, "DB_URL", "postgres://x");
        s.save(&p).unwrap();
        assert_eq!(s.load("local").unwrap().unwrap(), p);
        assert_eq!(s.list().unwrap(), DEFAULT_PROFILES);
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `save_edit`: a key new to a profile's part (the grid's `a` then
    /// `w`) is added to the same part of every other profile lacking it,
    /// empty, a placeholder, with the secret flag; `shared` neither gets
    /// one nor gives one; a profile that has the key keeps its value; a
    /// delete or a rename touches no other profile; a new profile copies
    /// nothing.
    #[test]
    fn save_edit_copies_a_new_key_to_every_other_profile_but_shared() {
        let (s, _) = mem();
        s.seed_defaults().unwrap();
        s.save(&EnvProfile::new(SHARED_PROFILE)).unwrap();
        let mut qa = s.load("qa").unwrap().unwrap();
        qa.set(Section::Http, "API_TOKEN", "qa-own");
        s.save(&qa).unwrap();

        let mut dev = s.load("dev").unwrap().unwrap();
        dev.set(Section::Http, "API_TOKEN", "t0k");
        dev.set(Section::Env, "FEATURE", "on");
        let copied = s.save_edit(&dev).unwrap();
        assert_eq!(copied, ["local", "qa", "prod", "sandbox"]);
        for name in ["local", "prod", "sandbox"] {
            let p = s.load(name).unwrap().unwrap();
            let t = p.get(Section::Http, "API_TOKEN").expect(name);
            assert!(t.placeholder && t.value.is_empty() && t.secret, "{name}");
            let f = p.get(Section::Env, "FEATURE").expect(name);
            assert!(f.placeholder && f.value.is_empty() && !f.secret, "{name}");
            assert!(p.get(Section::Env, "API_TOKEN").is_none(), "same part only");
        }
        let qa = s.load("qa").unwrap().unwrap();
        let t = qa.get(Section::Http, "API_TOKEN").unwrap();
        assert!(
            !t.placeholder && t.value == "qa-own",
            "an existing key is kept"
        );
        assert!(qa.get(Section::Env, "FEATURE").unwrap().placeholder);
        let shared = s.load(SHARED_PROFILE).unwrap().unwrap();
        assert_eq!(shared.var_count(), 0, "shared never receives copies");
        assert!(
            s.load("dev")
                .unwrap()
                .unwrap()
                .get(Section::Http, "API_TOKEN")
                .is_some_and(|v| v.value == "t0k")
        );

        // Saving again creates nothing.
        assert!(
            s.save_edit(&s.load("dev").unwrap().unwrap())
                .unwrap()
                .is_empty()
        );
        // A key created in `shared` is not copied.
        let mut sh = s.load(SHARED_PROFILE).unwrap().unwrap();
        sh.set(Section::Http, "COMMON", "c");
        assert!(s.save_edit(&sh).unwrap().is_empty());
        assert!(
            s.load("prod")
                .unwrap()
                .unwrap()
                .get(Section::Http, "COMMON")
                .is_none()
        );
        // A delete and a rename stay in their profile.
        let mut dev = s.load("dev").unwrap().unwrap();
        dev.remove(Section::Env, "FEATURE");
        dev.remove(Section::Http, "API_TOKEN");
        dev.set(Section::Http, "TOKEN_RENAMED", "t0k");
        assert!(s.save_edit(&dev).unwrap().is_empty());
        let prod = s.load("prod").unwrap().unwrap();
        assert!(
            prod.get(Section::Env, "FEATURE").is_some(),
            "not deleted elsewhere"
        );
        assert!(prod.get(Section::Http, "TOKEN_RENAMED").is_none());
        // A new profile (no stored version) creates no keys elsewhere.
        let mut fresh = EnvProfile::new("stage");
        fresh.set(Section::Http, "ONLY_STAGE", "1");
        assert!(s.save_edit(&fresh).unwrap().is_empty());
        assert!(
            s.load("prod")
                .unwrap()
                .unwrap()
                .get(Section::Http, "ONLY_STAGE")
                .is_none()
        );
        // The note the tabs show.
        assert_eq!(copied_note(&[]), "");
        assert_eq!(
            copied_note(&["qa".into(), "prod".into()]),
            " | new keys also added, empty, to qa, prod"
        );
    }
}
