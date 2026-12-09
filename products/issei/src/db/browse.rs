//! Read-only views of the store itself: which tables there are, their
//! columns, and their rows as text, for the store tab. Secrets are
//! masked here so every caller gets them masked.

use rusqlite::types::ValueRef;

use super::Db;

/// What a masked value is shown as.
pub const MASK: &str = "********";

/// `name` as a quoted SQL identifier. Table names come from
/// `sqlite_master`, so they are trusted; the quoting only keeps a name
/// with odd characters well-formed.
fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Every user table with its row count, in the order the schema
/// created them.
pub fn tables(db: &Db) -> anyhow::Result<Vec<(String, i64)>> {
    let names: Vec<String> = db
        .conn()
        .prepare(
            "SELECT name FROM sqlite_master
             WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
             ORDER BY rowid",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    names
        .into_iter()
        .map(|name| {
            let n: i64 = db.conn().query_row(
                &format!("SELECT count(*) FROM {}", quote(&name)),
                [],
                |r| r.get(0),
            )?;
            Ok((name, n))
        })
        .collect()
}

/// The column names of `table`, in declaration order.
pub fn columns(db: &Db, table: &str) -> anyhow::Result<Vec<String>> {
    let mut st = db
        .conn()
        .prepare(&format!("PRAGMA table_info({})", quote(table)))?;
    let cols = st.query_map([], |r| r.get::<_, String>(1))?;
    Ok(cols.collect::<Result<_, _>>()?)
}

/// One SQLite value as text: NULL is empty, a blob is its size.
fn text(v: ValueRef<'_>) -> String {
    match v {
        ValueRef::Null => String::new(),
        ValueRef::Integer(i) => i.to_string(),
        ValueRef::Real(f) => f.to_string(),
        ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned(),
        ValueRef::Blob(b) => format!("<{} bytes>", b.len()),
    }
}

/// When a row's `value` column is masked, judged from the row itself.
enum MaskRule {
    /// A settings row whose key (this column) names a token, secret or
    /// password.
    KeyNamesSecret(usize),
    /// An env var whose `secret` flag (this column) is set.
    Flagged(usize),
    /// Every row (the `tokens` table).
    Always,
}

impl MaskRule {
    /// The rule for `table` with columns `cols`; `None` = nothing masked.
    fn for_table(table: &str, cols: &[String]) -> Option<Self> {
        let at = |name: &str| cols.iter().position(|c| c == name);
        match table {
            "settings" => at("key").map(Self::KeyNamesSecret),
            "env_vars" | "project_env_vars" | "master_env" | "master_env_projects" => {
                at("secret").map(Self::Flagged)
            }
            "tokens" => Some(Self::Always),
            _ => None,
        }
    }

    fn masks(&self, row: &[String]) -> bool {
        match *self {
            Self::KeyNamesSecret(key) => names_secret(&row[key]),
            Self::Flagged(secret) => row[secret] == "1",
            Self::Always => true,
        }
    }
}

/// Whether a key names a token, secret or password.
fn names_secret(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    ["token", "secret", "password"]
        .iter()
        .any(|w| k.contains(w))
}

/// Every string under a secret-named field of a JSON document replaced
/// by [`MASK`] (a settings value is a JSON object with the secrets
/// inside, e.g. `work.jira_token`). An empty string stays empty, and a
/// field holding `KEY=value` pairs keeps the keys (see [`mask_pairs`]).
pub fn mask_json(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::Object(o) => {
            for (k, child) in o.iter_mut() {
                if names_secret(k) {
                    // Whole value, never pair by pair: a token may
                    // itself contain `=` (base64 padding).
                    if let serde_json::Value::String(s) = child
                        && !s.is_empty()
                    {
                        *s = MASK.to_string();
                    }
                } else {
                    mask_json(child);
                }
            }
        }
        serde_json::Value::Array(a) => a.iter_mut().for_each(mask_json),
        serde_json::Value::String(s) => *s = mask_pairs(s),
        _ => {}
    }
}

/// `KEY=value` pairs (one string, comma-separated) with the value of a
/// secret-named key replaced by [`MASK`]: the agent env and the token
/// endpoint's extra fields are typed as pairs and can hold a token.
/// Anything that is not such a pair is returned unchanged.
pub fn mask_pairs(s: &str) -> String {
    if !s.contains('=') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    for (i, part) in s.split(',').enumerate() {
        if i > 0 {
            out.push(',');
        }
        match part.split_once('=') {
            Some((k, v)) if !v.trim().is_empty() && crate::envfile::is_secret_pair(k.trim(), v) => {
                out.push_str(k);
                out.push('=');
                out.push_str(MASK);
            }
            _ => out.push_str(part),
        }
    }
    out
}

/// The first `limit` rows of `table`, every value as text, secrets
/// masked (see [`MASK`]).
pub fn rows(db: &Db, table: &str, limit: usize) -> anyhow::Result<Vec<Vec<String>>> {
    let mut st = db
        .conn()
        .prepare(&format!("SELECT * FROM {} LIMIT ?1", quote(table)))?;
    let cols: Vec<String> = st.column_names().map(String::from).collect();
    let n = cols.len();
    let mut out: Vec<Vec<String>> = st
        .query_map([limit as i64], |r| {
            (0..n).map(|i| Ok(text(r.get_ref(i)?))).collect()
        })?
        .collect::<Result<_, _>>()?;
    if let (Some(rule), Some(value)) = (
        MaskRule::for_table(table, &cols),
        cols.iter().position(|c| c == "value"),
    ) {
        for row in &mut out {
            // A settings value is JSON with the secrets inside (a bool
            // named `mask_secrets` stays readable); a secret-named key
            // masks a string value.
            if table == "settings"
                && let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&row[value])
            {
                mask_json(&mut v);
                row[value] = if matches!(v, serde_json::Value::String(_)) && rule.masks(row) {
                    MASK.to_string()
                } else {
                    v.to_string()
                };
            } else if rule.masks(row) {
                row[value] = MASK.to_string();
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::EnvName;

    fn db() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        (dir, db)
    }

    #[test]
    fn tables_in_schema_order_with_counts() {
        let (_d, db) = db();
        db.settings_set("a", "1").unwrap();
        db.settings_set("b", "2").unwrap();
        let t = tables(&db).unwrap();
        let names: Vec<&str> = t.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            [
                "settings",
                "projects",
                "apps",
                "env_vars",
                "runs",
                "run_backups",
                "lock",
                "stories",
                "story_repos",
                "story_turns",
                "profiles",
                "tokens",
                "run_pids",
                "project_onboarding",
                "project_envs",
                "project_env_vars",
                "master_env",
                "master_env_projects",
                "run_configs",
                "project_key_marks"
            ]
        );
        assert_eq!(t[0], ("settings".into(), 2));
        assert_eq!(t[1].1, 0);
        assert_eq!(
            columns(&db, "settings").unwrap(),
            vec!["key".to_string(), "value".to_string()]
        );
    }

    #[test]
    fn settings_mask_token_secret_password_keys() {
        let (_d, db) = db();
        db.settings_set("editor", "\"zed\"").unwrap();
        db.settings_set("jira_TOKEN", "\"t-1\"").unwrap();
        db.settings_set("client_Secret", "\"s-1\"").unwrap();
        db.settings_set("db_password", "\"p-1\"").unwrap();
        db.settings_set("mask_secrets", "true").unwrap();
        db.settings_set(
            "work",
            r#"{"jira_url":"https://j","jira_token":"t-2","token_client_secret":"s-2","agent_env":["A=1","GH_TOKEN=ghp-real"],"token_extra":"audience=x,client_secret=sh","local_servers":["aalpaca=http://127.0.0.1:11435"],"empty_token":""}"#,
        )
        .unwrap();
        let got = rows(&db, "settings", 100).unwrap();
        let get = |k: &str| got.iter().find(|r| r[0] == k).unwrap()[1].clone();
        assert_eq!(get("editor"), "\"zed\"");
        assert_eq!(get("jira_TOKEN"), MASK);
        assert_eq!(get("client_Secret"), MASK);
        assert_eq!(get("db_password"), MASK);
        assert_eq!(get("mask_secrets"), "true", "a flag, not a secret");
        let work = get("work");
        assert!(work.contains("\"jira_url\":\"https://j\""), "{work}");
        assert!(work.contains("\"jira_token\":\"********\""), "{work}");
        assert!(
            work.contains("\"token_client_secret\":\"********\""),
            "{work}"
        );
        assert!(work.contains("\"empty_token\":\"\""), "{work}");
        assert!(!work.contains("t-2") && !work.contains("s-2"), "{work}");
        // Pairs: a secret-named key hides its value, the rest stay
        // readable (they are what the user edits).
        assert!(work.contains("\"A=1\""), "{work}");
        assert!(work.contains(&format!("GH_TOKEN={MASK}")), "{work}");
        assert!(
            work.contains(&format!("\"token_extra\":\"{MASK}\"")),
            "a token-named field is masked whole, it may be one secret: {work}"
        );
        assert!(
            work.contains("aalpaca=http://127.0.0.1:11435"),
            "a server is not a secret: {work}"
        );
        assert!(
            !work.contains("ghp-real") && !work.contains("=sh"),
            "{work}"
        );
        assert_eq!(rows(&db, "settings", 2).unwrap().len(), 2, "limit");
        // A base64 secret keeps its padding hidden: never split on `=`.
        db.settings_set("work", r#"{"jira_token":"YWJjZA==","b":"x"}"#)
            .unwrap();
        let got = rows(&db, "settings", 100).unwrap();
        let work = got.iter().find(|r| r[0] == "work").unwrap()[1].clone();
        assert!(
            work.contains(&format!("\"jira_token\":\"{MASK}\"")) && !work.contains("YWJjZA"),
            "{work}"
        );
    }

    #[test]
    fn pairs_hide_only_the_secret_side() {
        assert_eq!(mask_pairs("GH_TOKEN=x"), format!("GH_TOKEN={MASK}"));
        assert_eq!(
            mask_pairs("audience=a, client_secret=s"),
            format!("audience=a, client_secret={MASK}")
        );
        assert_eq!(mask_pairs("A=1,B=2"), "A=1,B=2");
        assert_eq!(mask_pairs("TOKEN_URL=https://t"), "TOKEN_URL=https://t");
        assert_eq!(mask_pairs("GH_TOKEN="), "GH_TOKEN=");
        assert_eq!(mask_pairs("no pairs here"), "no pairs here");
    }

    #[test]
    fn env_vars_mask_rows_marked_secret() {
        let (_d, db) = db();
        db.conn()
            .execute_batch(
                "INSERT INTO projects (id, slug, name, root, added_at)
                     VALUES (1, 'p', 'p', '/p', 't');
                 INSERT INTO apps (id, project_id, app_id, name, dir, kind, role, env_target)
                     VALUES (1, 1, 'a', 'a', '.', 'node', 'server', '.env');
                 INSERT INTO env_vars (app_id, env, key, value, secret, updated_at)
                     VALUES (1, 'dev', 'PORT', '3000', 0, 't'),
                            (1, 'dev', 'API_KEY', 'sk-123', 1, 't');",
            )
            .unwrap();
        let cols = columns(&db, "env_vars").unwrap();
        let (k, v) = (
            cols.iter().position(|c| c == "key").unwrap(),
            cols.iter().position(|c| c == "value").unwrap(),
        );
        let got = rows(&db, "env_vars", 100).unwrap();
        let get = |key: &str| got.iter().find(|r| r[k] == key).unwrap()[v].clone();
        assert_eq!(get("PORT"), "3000");
        assert_eq!(get("API_KEY"), MASK);
        // The store itself is untouched.
        let stored = db.env_get(1, EnvName::Dev, "API_KEY").unwrap().unwrap();
        assert_eq!(stored.value, "sk-123");
    }

    #[test]
    fn tokens_are_always_masked() {
        let (_d, db) = db();
        db.token_set(
            "https://login/token|cid||",
            &crate::db::CachedToken {
                access_token: "eyJ.secret".into(),
                expires_at: 10,
                fetched_at: 1,
            },
        )
        .unwrap();
        let got = rows(&db, "tokens", 10).unwrap();
        assert_eq!(
            got,
            vec![vec![
                "https://login/token|cid||".to_string(),
                MASK.to_string(),
                "10".to_string(),
                "1".to_string()
            ]]
        );
    }

    #[test]
    fn story_turns_are_not_masked_and_null_blob_real_render() {
        let (_d, db) = db();
        db.conn()
            .execute_batch(
                "INSERT INTO stories (id, key, created_at) VALUES (1, 'S-1', 't');
                 INSERT INTO story_turns (story_id, role, body, created_at)
                     VALUES (1, 'user', 'my password is hunter2', 't');
                 CREATE TABLE odd (b BLOB, n TEXT, r REAL, i INTEGER);
                 INSERT INTO odd VALUES (x'00010203', NULL, 1.5, -7);",
            )
            .unwrap();
        let turns = rows(&db, "story_turns", 10).unwrap();
        assert!(turns[0].contains(&"my password is hunter2".to_string()));
        assert_eq!(
            rows(&db, "odd", 10).unwrap(),
            vec![vec![
                "<4 bytes>".to_string(),
                String::new(),
                "1.5".to_string(),
                "-7".to_string()
            ]]
        );
    }
}
