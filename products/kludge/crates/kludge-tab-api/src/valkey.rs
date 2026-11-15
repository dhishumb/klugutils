//! A read-only Valkey reader a tab can be handed without depending on the
//! Cloud tab: the HTTP tab's providers list (`[http.providers]`) reads its
//! keys and schemas through it. kludge-core implements it over the Cloud
//! tab's shared pool (`valkey_reader.rs`, feature `tab-cloud`); a build
//! without the Cloud addon hands the tab none.
//!
//! Every call returns at once with a [`Reply`]: the work runs on a worker
//! and the answer arrives on the channel, which the tab drains in
//! `Tab::poll` (never in `render`). Errors are one line, never a
//! password.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::mpsc;

/// The answer to one call, sent once.
pub type Reply<T> = mpsc::Receiver<Result<T, String>>;

/// The most keys a [`ValkeyReader::scan`] returns.
pub const SCAN_CAP: usize = 10_000;

/// Read-only Valkey access for a tab. `conn` is a Valkey connection alias
/// (the Cloud tab's `cloud/valkey` rows, the profile's `[aws]` caches) or a
/// bare `redis://` / `rediss://` URL.
pub trait ValkeyReader: Send + Sync {
    /// Every key matching `pattern` (a full SCAN, capped at [`SCAN_CAP`]),
    /// on connection `conn` (alias or URL).
    fn scan(&self, conn: &str, pattern: &str) -> Reply<Vec<String>>;
    /// `GET key`, or `HGET key field` with a field; `None` when the key /
    /// field is absent.
    fn read(&self, conn: &str, key: &str, field: Option<&str>) -> Reply<Option<String>>;
    /// The type of `key` (`string`, `hash`, ... `none`).
    fn key_type(&self, conn: &str, key: &str) -> Reply<String>;
    /// The profile whose connections and credentials the next calls use
    /// (the session's app profile; the default ignores it).
    fn set_profile(&self, _profile: &str) {}
}

/// A value in [`MockValkeyReader`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MockValue {
    Str(String),
    Hash(BTreeMap<String, String>),
}

/// An in-memory [`ValkeyReader`] answering at once, with a call log (tests
/// and the glyph guard's screens). One keyspace for every connection.
#[derive(Default)]
pub struct MockValkeyReader {
    keys: Mutex<BTreeMap<String, MockValue>>,
    calls: Mutex<Vec<String>>,
    error: Mutex<Option<String>>,
}

impl MockValkeyReader {
    /// An empty keyspace.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set string `key` to `value`.
    pub fn set_string(&self, key: &str, value: &str) {
        self.lock_keys()
            .insert(key.to_string(), MockValue::Str(value.to_string()));
    }

    /// Set `field` of hash `key` to `value` (a string key of that name is
    /// replaced).
    pub fn set_hash(&self, key: &str, field: &str, value: &str) {
        let mut keys = self.lock_keys();
        let e = keys
            .entry(key.to_string())
            .or_insert_with(|| MockValue::Hash(BTreeMap::new()));
        if !matches!(e, MockValue::Hash(_)) {
            *e = MockValue::Hash(BTreeMap::new());
        }
        if let MockValue::Hash(h) = e {
            h.insert(field.to_string(), value.to_string());
        }
    }

    /// Every later call answers `Err(msg)` (`None`: answer again).
    pub fn fail_with(&self, msg: Option<&str>) {
        *self.error.lock().unwrap_or_else(|e| e.into_inner()) = msg.map(str::to_string);
    }

    /// The calls so far: `SCAN <conn> <pattern>`, `TYPE <conn> <key>`,
    /// `GET <conn> <key>`, `HGET <conn> <key> <field>`.
    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Forget the call log.
    pub fn clear_calls(&self) {
        self.calls.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    fn lock_keys(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, MockValue>> {
        self.keys.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn log(&self, line: String) {
        self.calls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(line);
    }

    fn answer<T>(&self, v: impl FnOnce() -> T) -> Reply<T> {
        let (tx, rx) = mpsc::channel();
        let err = self.error.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let _ = tx.send(match err {
            Some(e) => Err(e),
            None => Ok(v()),
        });
        rx
    }
}

impl ValkeyReader for MockValkeyReader {
    fn scan(&self, conn: &str, pattern: &str) -> Reply<Vec<String>> {
        self.log(format!("SCAN {conn} {pattern}"));
        self.answer(|| {
            self.lock_keys()
                .keys()
                .filter(|k| glob_match(pattern, k))
                .take(SCAN_CAP)
                .cloned()
                .collect()
        })
    }

    fn read(&self, conn: &str, key: &str, field: Option<&str>) -> Reply<Option<String>> {
        match field {
            Some(f) => self.log(format!("HGET {conn} {key} {f}")),
            None => self.log(format!("GET {conn} {key}")),
        }
        self.answer(|| match (self.lock_keys().get(key), field) {
            (Some(MockValue::Str(s)), None) => Some(s.clone()),
            (Some(MockValue::Hash(h)), Some(f)) => h.get(f).cloned(),
            _ => None,
        })
    }

    fn key_type(&self, conn: &str, key: &str) -> Reply<String> {
        self.log(format!("TYPE {conn} {key}"));
        self.answer(|| {
            match self.lock_keys().get(key) {
                Some(MockValue::Str(_)) => "string",
                Some(MockValue::Hash(_)) => "hash",
                None => "none",
            }
            .to_string()
        })
    }
}

/// Valkey's `MATCH`: `*` any run, `?` one character, `\x` a literal `x`
/// (no `[...]` classes).
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        let lit = |pi: usize| -> Option<(char, usize)> {
            match p.get(pi)? {
                '\\' => p.get(pi + 1).map(|c| (*c, 2)),
                c => Some((*c, 1)),
            }
        };
        match p.get(pi) {
            Some('*') => {
                star = Some((pi, ti));
                pi += 1;
                continue;
            }
            Some('?') => {
                pi += 1;
                ti += 1;
                continue;
            }
            _ => {}
        }
        if let Some((c, w)) = lit(pi)
            && c == t[ti]
        {
            pi += w;
            ti += 1;
            continue;
        }
        match star {
            Some((sp, st)) => {
                pi = sp + 1;
                ti = st + 1;
                star = Some((sp, st + 1));
            }
            None => return false,
        }
    }
    while p.get(pi) == Some(&'*') {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_matches_like_valkey() {
        assert!(glob_match("adaptv2:dev:*", "adaptv2:dev:RepAvailability"));
        assert!(glob_match("adaptv2:dev:*", "adaptv2:dev:"));
        assert!(!glob_match("adaptv2:dev:*", "adaptv2:qa:x"));
        assert!(glob_match("a?c", "abc"));
        assert!(glob_match("*:schema", "p:x:schema"));
        assert!(glob_match("a\\*b", "a*b"));
        assert!(!glob_match("a\\*b", "axb"));
    }

    #[test]
    fn the_mock_answers_and_logs() {
        let m = MockValkeyReader::new();
        m.set_string("p:A:schema", "{}");
        m.set_hash("p:B", "schema", "{\"x\":1}");
        let scan = m.scan("c", "p:*").recv().unwrap().unwrap();
        assert_eq!(scan, vec!["p:A:schema", "p:B"]);
        assert_eq!(m.key_type("c", "p:B").recv().unwrap().unwrap(), "hash");
        assert_eq!(m.key_type("c", "nope").recv().unwrap().unwrap(), "none");
        assert_eq!(
            m.read("c", "p:B", Some("schema")).recv().unwrap().unwrap(),
            Some("{\"x\":1}".to_string())
        );
        assert_eq!(m.read("c", "p:B", None).recv().unwrap().unwrap(), None);
        m.fail_with(Some("valkey c: down"));
        assert_eq!(
            m.scan("c", "*").recv().unwrap(),
            Err("valkey c: down".to_string())
        );
        assert_eq!(
            m.calls(),
            vec![
                "SCAN c p:*",
                "TYPE c p:B",
                "TYPE c nope",
                "HGET c p:B schema",
                "GET c p:B",
                "SCAN c *",
            ]
        );
    }
}
