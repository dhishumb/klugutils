//! The `tokens` table: the bearer tokens the story API's OAuth endpoint
//! issued, kept until they expire so a token is fetched once and reused
//! by every call, in this process and the next (the TUI, `issei story
//! add`). Kludge's HTTP tab keeps its tokens the same way; the row shape
//! and the staleness rule are copied from its `oauth` module.
//!
//! A row is keyed by [`crate::work::oauth::TokenConfig::cache_key`]
//! (endpoint, client, scope, audience): new credentials for the same
//! endpoint replace the row. The token sits in the `value` column so
//! the store tab masks it like every other secret.

use rusqlite::{OptionalExtension, params};

use super::Db;

/// How long before its expiry a token stops being used (a call that
/// starts with a token about to expire would fail mid-way).
pub const EARLY_SECS: i64 = 30;

/// How long a token whose endpoint gave no expiry is reused.
pub const NO_EXPIRY_REUSE_SECS: i64 = 60;

/// One cached token. `Debug` masks it.
#[derive(Clone, PartialEq, Eq)]
pub struct CachedToken {
    pub access_token: String,
    /// Unix seconds; 0 = no expiry known.
    pub expires_at: i64,
    /// Unix seconds.
    pub fetched_at: i64,
}

impl std::fmt::Debug for CachedToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CachedToken")
            .field("access_token", &super::browse::MASK)
            .field("expires_at", &self.expires_at)
            .field("fetched_at", &self.fetched_at)
            .finish()
    }
}

impl CachedToken {
    /// Not stale at `now` (Unix seconds): the expiry, less
    /// [`EARLY_SECS`], is ahead, or, with no expiry known, the token was
    /// fetched under [`NO_EXPIRY_REUSE_SECS`] ago.
    pub fn still_good(&self, now: i64) -> bool {
        !self.access_token.is_empty()
            && if self.expires_at > 0 {
                self.expires_at - EARLY_SECS > now
            } else {
                now - self.fetched_at < NO_EXPIRY_REUSE_SECS
            }
    }
}

/// Unix seconds now.
pub fn now_secs() -> i64 {
    jiff::Timestamp::now().as_second()
}

impl Db {
    /// The token under `key`, good or not.
    pub fn token_get(&self, key: &str) -> anyhow::Result<Option<CachedToken>> {
        Ok(self
            .conn
            .query_row(
                "SELECT value, expires_at, fetched_at FROM tokens WHERE key = ?1",
                [key],
                |r| {
                    Ok(CachedToken {
                        access_token: r.get(0)?,
                        expires_at: r.get(1)?,
                        fetched_at: r.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    /// The token under `key` while it is good; a stale one is deleted
    /// on the spot so a failed fetch leaves no expired token behind.
    pub fn token_take(&self, key: &str, now: i64) -> anyhow::Result<Option<CachedToken>> {
        match self.token_get(key)? {
            Some(t) if t.still_good(now) => Ok(Some(t)),
            Some(_) => {
                self.token_forget(key)?;
                Ok(None)
            }
            None => Ok(None),
        }
    }

    /// Store `t` under `key`, replacing what was there.
    pub fn token_set(&self, key: &str, t: &CachedToken) -> anyhow::Result<()> {
        self.conn.execute(
            "INSERT INTO tokens (key, value, expires_at, fetched_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value,
                                           expires_at = excluded.expires_at,
                                           fetched_at = excluded.fetched_at",
            params![key, t.access_token, t.expires_at, t.fetched_at],
        )?;
        Ok(())
    }

    /// Drop the token under `key` (a 401 from the API); whether there
    /// was one.
    pub fn token_forget(&self, key: &str) -> anyhow::Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM tokens WHERE key = ?1", [key])?
            > 0)
    }

    /// Drop every cached token (`issei token clear --cached`); how many.
    pub fn token_forget_all(&self) -> anyhow::Result<usize> {
        Ok(self.conn.execute("DELETE FROM tokens", [])?)
    }

    /// Delete every token that is stale at `now`; how many went.
    pub fn prune_tokens(&self, now: i64) -> anyhow::Result<usize> {
        let mut st = self
            .conn
            .prepare("SELECT key, value, expires_at, fetched_at FROM tokens")?;
        let rows: Vec<(String, CachedToken)> = st
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    CachedToken {
                        access_token: r.get(1)?,
                        expires_at: r.get(2)?,
                        fetched_at: r.get(3)?,
                    },
                ))
            })?
            .collect::<Result<_, _>>()?;
        let mut n = 0;
        for (key, t) in rows {
            if !t.still_good(now) && self.token_forget(&key)? {
                n += 1;
            }
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tok(expires_at: i64, fetched_at: i64) -> CachedToken {
        CachedToken {
            access_token: "abc".into(),
            expires_at,
            fetched_at,
        }
    }

    #[test]
    fn still_good_rule() {
        assert!(tok(1000, 0).still_good(1000 - EARLY_SECS - 1));
        assert!(!tok(1000, 0).still_good(1000 - EARLY_SECS));
        assert!(tok(0, 500).still_good(500 + NO_EXPIRY_REUSE_SECS - 1));
        assert!(!tok(0, 500).still_good(500 + NO_EXPIRY_REUSE_SECS));
        let mut empty = tok(i64::MAX, 0);
        empty.access_token.clear();
        assert!(!empty.still_good(0));
        assert!(!format!("{:?}", tok(1, 1)).contains("abc"));
    }

    #[test]
    fn set_take_forget_prune() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        assert_eq!(db.token_get("k").unwrap(), None);
        db.token_set("k", &tok(1000, 900)).unwrap();
        db.token_set("k", &tok(2000, 900)).unwrap();
        assert_eq!(db.token_get("k").unwrap(), Some(tok(2000, 900)));
        // Good: taken and kept.
        assert_eq!(db.token_take("k", 1000).unwrap(), Some(tok(2000, 900)));
        assert!(db.token_get("k").unwrap().is_some());
        // Stale: gone on the spot.
        assert_eq!(db.token_take("k", 1990).unwrap(), None);
        assert_eq!(db.token_get("k").unwrap(), None);
        assert!(!db.token_forget("k").unwrap());
        db.token_set("a", &tok(100, 0)).unwrap();
        db.token_set("b", &tok(10_000, 0)).unwrap();
        assert_eq!(db.prune_tokens(500).unwrap(), 1);
        assert!(db.token_get("a").unwrap().is_none());
        assert!(db.token_get("b").unwrap().is_some());
        assert!(db.token_forget("b").unwrap());
        db.token_set("c", &tok(10_000, 0)).unwrap();
        db.token_set("d", &tok(10_000, 0)).unwrap();
        assert_eq!(db.token_forget_all().unwrap(), 2);
        assert_eq!(db.token_forget_all().unwrap(), 0);
        // The store survives a reopen with the token in it.
        db.token_set("k", &tok(3000, 0)).unwrap();
        drop(db);
        let db = Db::open(dir.path()).unwrap();
        assert_eq!(db.token_get("k").unwrap(), Some(tok(3000, 0)));
    }
}
