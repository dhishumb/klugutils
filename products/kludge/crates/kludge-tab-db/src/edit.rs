//! `e`: the focused row's payload in the shared vim `Buffer` (a scratch,
//! host-persisted: no `SharedDocs`), over the three panes like the
//! Settings tab's raw mode. `:w` / `:wq` / `:x` are intercepted: the text
//! is checked here, on the session thread (parsing only), then written on
//! a blocking worker through the table's owner - never a raw `kv.put` for
//! a table that has one:
//!
//! | table | check | write |
//! | ----- | ----- | ----- |
//! | `config/docs` | the shell's validator (`config_hub::validate`, the real parsers) | `ConfigStore::save` (history), then `TabAction::ConfigChanged` |
//! | `env/profiles` | parses as `EnvProfile`, its `name` is the row's | `EnvStore::save` (history, bumps `env_generation`) |
//! | a table with a [`RowWriter`] (`cloud/valkey`, from the shell) | the writer's `check` | the writer's `write` |
//! | anything else | a JSON row must still be JSON (stored compact); text as typed | `KvStore::put` |
//!
//! Refused outright ([`refused_table`]): the coder index tables (derived
//! from files), `notes/items` (the Notes view keeps the embedding in step)
//! and `cloud/creds` / `http/oauth_tokens` (secret credentials / tokens).
//! Refused per row ([`editable_text`]): a payload that is not UTF-8 text.

use std::sync::Arc;

use kludge_buffer::Buffer;
use kludge_storage::{
    CLOUD_CREDS_TABLE, ConfigStore, DOCS_TABLE, ENV_PROFILES_TABLE, EnvProfile, EnvStore, KvStore,
    NOTES_TABLE, normalize_profile_name,
};

/// A check or a write of one row: `(key, edited text)`.
pub type RowFn = Arc<dyn Fn(&[u8], &str) -> Result<(), String> + Send + Sync>;

/// How the DB view writes a table another crate owns (the shell hands
/// these in, so this crate depends on no tab crate): `check` parses the
/// edited text on the session thread (`Err` = why it is not saved,
/// nothing written); `write` stores it through the owner on a blocking
/// worker (bumping whatever generation the owner's readers watch).
#[derive(Clone)]
pub struct RowWriter {
    pub check: RowFn,
    pub write: RowFn,
}

/// The config documents' validator: `(document, text)`, `Err` = the
/// message (the Settings tab's `DocSchema::validate`).
pub type DocValidate = fn(&str, &str) -> Result<(), String>;

/// What the modeline says while a row is open.
pub(crate) const MODELINE_HINT: &str = ":w save  :q close  (dirty: :q! discards)";

/// An open row editor.
pub(crate) struct RowEdit {
    pub table: String,
    pub key: Vec<u8>,
    pub buffer: Box<Buffer>,
    /// The stored payload was JSON: the edit must still parse.
    pub json: bool,
    /// A `:w` is on the worker: `Some(close after)`.
    pub saving: Option<bool>,
}

impl RowEdit {
    /// The buffer over `text` (`json`: pretty-printed already),
    /// highlighted by what it is.
    pub fn open(table: &str, key: &[u8], text: String, json: bool) -> Self {
        let mut buffer = Box::new(Buffer::scratch_host_persisted(
            format!("[{table}/{}]", crate::render_key(key)),
            text,
        ));
        buffer.syntax_ext = Some(
            if json {
                "json"
            } else if table == DOCS_TABLE {
                "toml"
            } else {
                "txt"
            }
            .into(),
        );
        buffer.set_status_info(MODELINE_HINT);
        Self {
            table: table.to_string(),
            key: key.to_vec(),
            buffer,
            json,
            saving: None,
        }
    }
}

/// Why rows of `table` are never edited here, if they are not.
pub(crate) fn refused_table(table: &str) -> Option<&'static str> {
    if kludge_agents::index::INDEX_TABLES.contains(&table) {
        Some("derived from files: re-run !index")
    } else if table == NOTES_TABLE {
        Some("edit in the Notes view (1)")
    } else if table == CLOUD_CREDS_TABLE {
        Some("secret temporary credentials: kludge cloud logout removes them")
    } else if table == kludge_storage::HTTP_OAUTH_TOKENS_TABLE {
        Some("secret OAuth tokens: o on the request in the HTTP tab clears them")
    } else {
        None
    }
}

/// The text a payload opens as and whether it is JSON (pretty-printed at
/// 2 spaces, key order kept), or why it can't be edited.
pub(crate) fn editable_text(value: &[u8]) -> Result<(String, bool), String> {
    let text = std::str::from_utf8(value)
        .ok()
        .filter(|t| !t.contains('\0'))
        .ok_or_else(|| format!("not text ({} bytes)", value.len()))?;
    Ok(match kludge_buffer::json::pretty(text) {
        Some(p) => (p.text, true),
        None => (text.to_string(), false),
    })
}

/// A checked edit, ready for the worker.
pub(crate) enum Prepared {
    Doc {
        doc: String,
        text: String,
    },
    Profile(EnvProfile),
    Owner {
        write: RowFn,
        key: Vec<u8>,
        text: String,
    },
    Raw {
        table: String,
        key: Vec<u8>,
        bytes: Vec<u8>,
    },
}

/// Check `text` as the new payload of `table`/`key` (see the module
/// table). Pure: no store I/O.
pub(crate) fn prepare(
    table: &str,
    key: &[u8],
    text: &str,
    json: bool,
    validate: Option<DocValidate>,
    writer: Option<&RowWriter>,
) -> Result<Prepared, String> {
    let key_str = || {
        std::str::from_utf8(key)
            .map(str::to_string)
            .map_err(|_| "the row's key is not text".to_string())
    };
    if table == DOCS_TABLE {
        let doc = key_str()?;
        let validate = validate.ok_or("no config validator in this build")?;
        validate(&doc, text)?;
        return Ok(Prepared::Doc {
            doc,
            text: text.to_string(),
        });
    }
    if table == ENV_PROFILES_TABLE {
        let row = key_str()?;
        let p: EnvProfile =
            serde_json::from_str(text).map_err(|e| format!("not a profile: {e}"))?;
        if normalize_profile_name(&p.name) != normalize_profile_name(&row) {
            return Err(format!(
                "`name` is `{}`, the row is `{row}` (rename a profile in Settings)",
                p.name
            ));
        }
        return Ok(Prepared::Profile(p));
    }
    if let Some(w) = writer {
        (w.check)(key, text)?;
        return Ok(Prepared::Owner {
            write: w.write.clone(),
            key: key.to_vec(),
            text: text.to_string(),
        });
    }
    let bytes = if json {
        if let Some(why) = kludge_buffer::json::error_at(text) {
            return Err(format!("not JSON: {why}"));
        }
        compact_json(text).into_bytes()
    } else {
        text.as_bytes().to_vec()
    };
    Ok(Prepared::Raw {
        table: table.to_string(),
        key: key.to_vec(),
        bytes,
    })
}

/// Write `p` (on a blocking worker); the stored payload's size after.
pub(crate) fn write(
    kv: &Arc<dyn KvStore>,
    table: &str,
    key: &[u8],
    p: Prepared,
) -> Result<usize, String> {
    match p {
        Prepared::Doc { doc, text } => ConfigStore::new(kv.clone()).save(&doc, &text)?,
        Prepared::Profile(p) => EnvStore::new(kv.clone()).save(&p)?,
        Prepared::Owner { write, key, text } => write(&key, &text)?,
        Prepared::Raw { table, key, bytes } => kv.put(&table, &key, &bytes)?,
    }
    Ok(kv.get(table, key)?.map_or(0, |v| v.len()))
}

/// Valid JSON `src` without the whitespace between tokens - the stored
/// form - keeping key order and number spelling byte for byte
/// (`serde_json::to_vec` of a `Value` would re-sort the keys).
pub(crate) fn compact_json(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut in_str = false;
    let mut escaped = false;
    for c in src.chars() {
        if in_str {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
        } else if c == '"' {
            in_str = true;
            out.push(c);
        } else if !matches!(c, ' ' | '\t' | '\n' | '\r') {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_keeps_order_strings_and_numbers() {
        let pretty = "{\n  \"b\": [1, 2.50e3],\n  \"a\": \"x \\\" y\\\\\",\n  \"c\": {}\n}\n";
        assert_eq!(
            compact_json(pretty),
            r#"{"b":[1,2.50e3],"a":"x \" y\\","c":{}}"#
        );
        let v: serde_json::Value = serde_json::from_str(&compact_json(pretty)).unwrap();
        assert_eq!(v["a"], "x \" y\\");
    }

    #[test]
    fn what_opens_and_what_is_refused() {
        assert_eq!(
            editable_text(br#"{"a":1}"#).unwrap(),
            ("{\n  \"a\": 1\n}".to_string(), true)
        );
        assert_eq!(
            editable_text(b"k = 1\n").unwrap(),
            ("k = 1\n".into(), false)
        );
        assert_eq!(
            editable_text(&[0xff, 0x00, 0x01]).unwrap_err(),
            "not text (3 bytes)"
        );
        assert_eq!(editable_text(b"a\0b").unwrap_err(), "not text (3 bytes)");
        assert_eq!(
            refused_table("coder/index/chunks"),
            Some("derived from files: re-run !index")
        );
        assert!(refused_table("coder/index/meta").is_some());
        assert_eq!(
            refused_table("notes/items"),
            Some("edit in the Notes view (1)")
        );
        assert!(refused_table("cloud/creds").is_some());
        assert!(refused_table("http/oauth_tokens").is_some());
        assert_eq!(refused_table("http/collections"), None);
    }
}
