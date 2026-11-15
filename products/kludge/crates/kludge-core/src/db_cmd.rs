//! `kludge db list | rows | get | delete | drop | compact | clear-history
//! | clear-index | vacuum | export | import | seal | recover` - look after
//! the store (`~/.kludge/kludge.db`, one SQLCipher file; `export` /
//! `import` are `db_transfer.rs`, `seal` / `recover` `db_recovery.rs`).
//!
//! `rows` and `get` ([`parse_read`] -> [`exec_read`]) are read-only
//! peeks for scripts (the Pluck app): they open the file read-only
//! (`SqliteStore::open_read_only`, never through the server), follow the
//! `cli_out` contract (`--json`, exit 0 / 1 / 2) and show every value
//! through `kludge_storage::mask_value` - the rule the DB view's Detail
//! uses too - so a secret is `********` unless `get --reveal`.
//!
//! Reads (`list`, the counts a confirmation shows) go straight to the
//! database. Writes go through the running server when there is one
//! (`ClientMsg::DbOp` -> [`perform`]), so its open handles and every
//! session see them; without one they run here, on a directly opened
//! store. Every destructive command first prints what it will do and
//! then needs `--yes` (not a terminal) or a typed `y` (a terminal); a
//! `drop` of a table with rows needs the table's name typed instead
//! ([`confirm_needed`]). `config/docs` and `env/profiles` hold the
//! user's config and profiles: `drop` refuses them without `--force`,
//! and so does [`perform`] on the server side.
//!
//! `compact` hands the pages deleted rows freed back to the file system
//! (`PRAGMA incremental_vacuum` for one table, `VACUUM` - the file
//! rewritten - for all); deleted rows' bytes are zeroed at delete time
//! (`secure_delete`), so compaction only gives space back.

use std::io::{BufRead, IsTerminal, Write};
use std::sync::Arc;

use color_eyre::eyre::eyre;
use kludge_ipc::DbOp;
use kludge_storage::{
    CompactReport, DOCS_TABLE, ENV_HISTORY_TABLE, ENV_PROFILES_TABLE, HISTORY_TABLE, KvStore,
    SqliteStore,
};

use crate::cli_out::{Args, EXIT_USAGE, Out, Usage, table};

/// Tables `drop` refuses without `--force`: they hold the user's config.
pub(crate) const PROTECTED: [&str; 2] = [DOCS_TABLE, ENV_PROFILES_TABLE];

/// The HTTP tab's request log (keys: big-endian unix ms).
const HTTP_HISTORY_TABLE: &str = "http/history";

/// The coder index's tables are every table under these (the chunks and
/// their meta, the symbols, names, edges and version of 5.0).
const INDEX_PREFIXES: [&str; 2] = ["coder/index/", "kg/"];

/// Default `--keep` for `clear-history`.
pub(crate) const HISTORY_KEEP_DEFAULT: usize = 5;

/// Default `-n` for `rows`.
pub(crate) const ROWS_DEFAULT: usize = 200;

/// A `rows` preview's longest, in characters (`...` included).
pub(crate) const PREVIEW_CHARS: usize = 120;

/// Each verb's usage (the first line) and what it does: `rows` / `get`
/// usage errors and shell completion (`completions.rs`) read it.
pub(crate) const VERBS: &[(&str, &str)] = &[
    (
        "list",
        "kludge db list\n\
         Tables: rows, bytes; the full-text indexes; the file's size.",
    ),
    (
        "rows",
        "kludge db rows <table> [--prefix <key>] [-n 200] [--after <key>] [--json]\n\
         Rows in key order, at most -n: `key  bytes  preview` (the value on one\n\
         line, cut at 120 characters, secrets masked); `next: <key>` when more\n\
         follow - pass it to --after. A key that is not text reads hex:<hex>.",
    ),
    (
        "get",
        "kludge db get <table> <key> [--reveal] [--json]\n\
         One row's value: pretty JSON, else the text, else (binary, N bytes).\n\
         Secrets masked unless --reveal.",
    ),
    (
        "delete",
        "kludge db delete <table> <key> [--prefix] [--yes]\n\
         Delete a row (every row whose key starts with <key>, with --prefix).",
    ),
    (
        "drop",
        "kludge db drop <table> [--force] [--yes]\n\
         Drop a table (config/docs and env/profiles need --force).",
    ),
    (
        "compact",
        "kludge db compact [table]\n\
         Shrink the database file: give the space deleted rows held back\n\
         (no table: VACUUM, the whole file rewritten).",
    ),
    (
        "clear-history",
        "kludge db clear-history [config|profiles|http] [--keep 5] [--yes]\n\
         Keep the newest N history rows per document / profile / of the HTTP log.",
    ),
    (
        "clear-index",
        "kludge db clear-index [--yes]\n\
         Empty the coder index (`!index` rebuilds).",
    ),
    (
        "vacuum",
        "kludge db vacuum [--yes]\n\
         Remove leftovers of tables that are gone.",
    ),
    ("export", crate::db_transfer::EXPORT_USAGE),
    ("import", crate::db_transfer::IMPORT_USAGE),
    ("seal", crate::db_recovery::SEAL_USAGE),
    ("recover", crate::db_recovery::RECOVER_USAGE),
    ("unlock", crate::db_recovery::UNLOCK_USAGE),
    ("backup", crate::db_recovery::BACKUP_USAGE),
];

/// The usage of `verb` ("" for an unknown one).
pub(crate) fn usage_of(verb: &str) -> &'static str {
    VERBS
        .iter()
        .find(|(v, _)| *v == verb)
        .map_or("", |(_, u)| u)
}

/// A parsed `rows` / `get`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ReadCmd {
    Rows {
        table: String,
        prefix: Vec<u8>,
        after: Option<Vec<u8>>,
        n: usize,
        json: bool,
    },
    Get {
        table: String,
        /// As typed (`hex:<hex>` tried decoded first).
        key: String,
        reveal: bool,
        json: bool,
    },
}

/// The marker of a key shown as hex (not text).
const HEX_KEY: &str = "hex:";

/// A key as `rows` / `get` show it: the text when it is UTF-8 with no
/// control character, else `hex:<lowercase hex>` (an 8-byte time key).
pub(crate) fn key_text(k: &[u8]) -> String {
    match std::str::from_utf8(k) {
        Ok(s) if !s.is_empty() && !s.starts_with(HEX_KEY) && !s.chars().any(char::is_control) => {
            s.to_string()
        }
        _ => format!("{HEX_KEY}{}", kludge_storage::fts::key_id(k)),
    }
}

/// A key as typed: `hex:<hex>` decoded, anything else its bytes.
fn key_arg(s: &str) -> Vec<u8> {
    s.strip_prefix(HEX_KEY)
        .and_then(kludge_storage::fts::id_key)
        .unwrap_or_else(|| s.as_bytes().to_vec())
}

/// Parse `rows` / `get`'s arguments (pure).
pub(crate) fn parse_read(verb: &str, args: &[String]) -> Result<ReadCmd, Usage> {
    let mut a = Args::new(args);
    let json = a.flag(&["--json"]);
    match verb {
        "rows" => {
            let prefix = a
                .value(&["--prefix"])?
                .map(|p| key_arg(&p))
                .unwrap_or_default();
            let after = a.value(&["--after"])?.map(|k| key_arg(&k));
            let n = a.number(&["-n"], ROWS_DEFAULT)?;
            if n == 0 {
                return Err(Usage("-n: at least 1".into()));
            }
            let mut pos = a.positionals(1, 1)?;
            Ok(ReadCmd::Rows {
                table: pos.remove(0),
                prefix,
                after,
                n,
                json,
            })
        }
        "get" => {
            let reveal = a.flag(&["--reveal"]);
            let mut pos = a.positionals(2, 2)?;
            let key = pos.pop().unwrap_or_default();
            Ok(ReadCmd::Get {
                table: pos.remove(0),
                key,
                reveal,
                json,
            })
        }
        v => Err(Usage(format!("unknown db verb `{v}`"))),
    }
}

/// `s` cut to [`PREVIEW_CHARS`] characters, the cut marked `...`.
fn cap_preview(s: String) -> String {
    if s.chars().count() <= PREVIEW_CHARS {
        return s;
    }
    let mut out: String = s.chars().take(PREVIEW_CHARS - 3).collect();
    out.push_str("...");
    out
}

/// `table` is one to read: a full-text index or a name no table has is
/// exit 1.
fn readable(db: &SqliteStore, table: &str) -> Result<(), Out> {
    if kludge_storage::fts::is_text_index(table) {
        return Err(Out::failure(format!(
            "{table} is a full-text index, not a table"
        )));
    }
    match db.tables() {
        Ok(ts) if ts.iter().any(|t| t == table) => Ok(()),
        Ok(_) => Err(Out::failure(format!(
            "no table `{table}` (kludge db list names them)"
        ))),
        Err(e) => Err(Out::failure(format!("db: {e}"))),
    }
}

/// Run a parsed `rows` / `get` over a store opened read-only.
pub(crate) fn exec_read(db: &SqliteStore, cmd: ReadCmd) -> Out {
    match cmd {
        ReadCmd::Rows {
            table,
            prefix,
            after,
            n,
            json,
        } => {
            if let Err(out) = readable(db, &table) {
                return out;
            }
            let mut page =
                match db.rows_page(&table, &prefix, after.as_deref(), n.saturating_add(1)) {
                    Ok(p) => p,
                    Err(e) => return Out::failure(format!("db: {e}")),
                };
            let more = page.len() > n;
            page.truncate(n);
            let next = more
                .then(|| page.last().map(|(k, _)| key_text(k)))
                .flatten();
            let mut lines = Vec::new();
            let mut rows = Vec::new();
            for (k, v) in &page {
                let m = kludge_storage::mask_value(&table, v);
                let key = key_text(k);
                let preview = cap_preview(m.shown.one_line());
                lines.push(vec![key.clone(), v.len().to_string(), preview.clone()]);
                rows.push(serde_json::json!({
                    "key": key,
                    "bytes": v.len(),
                    "preview": preview,
                    "masked": m.masked,
                }));
            }
            let mut text = table_text(&lines);
            if let Some(k) = &next {
                text.push_str(&format!("next: {k}\n"));
            }
            Out::data(
                json,
                serde_json::json!({"table": table, "rows": rows, "next": next}),
                text,
            )
        }
        ReadCmd::Get {
            table,
            key,
            reveal,
            json,
        } => {
            if let Err(out) = readable(db, &table) {
                return out;
            }
            let mut tries = vec![key_arg(&key)];
            if tries[0] != key.as_bytes() {
                tries.push(key.as_bytes().to_vec());
            }
            let mut found = None;
            for k in tries {
                match db.get(&table, &k) {
                    Ok(Some(v)) => {
                        found = Some((k, v));
                        break;
                    }
                    Ok(None) => {}
                    Err(e) => return Out::failure(format!("db: {e}")),
                }
            }
            let Some((k, v)) = found else {
                return Out::failure(format!("no row `{key}` in `{table}`"));
            };
            let (shown, masked) = if reveal {
                (kludge_storage::shown_value(&v), false)
            } else {
                let m = kludge_storage::mask_value(&table, &v);
                (m.shown, m.masked)
            };
            let value = shown.pretty();
            let mut text = value.clone();
            if !text.ends_with('\n') {
                text.push('\n');
            }
            let out = Out::data(
                json,
                serde_json::json!({
                    "table": table,
                    "key": key_text(&k),
                    "value": value,
                    "masked": masked,
                    "bytes": v.len(),
                }),
                text,
            );
            if masked {
                out.note("db get: secret values masked (--reveal shows them)")
            } else {
                out
            }
        }
    }
}

/// [`table`] with no rows as nothing.
fn table_text(rows: &[Vec<String>]) -> String {
    if rows.is_empty() {
        String::new()
    } else {
        table(rows)
    }
}

/// `kludge db rows | get <args>`: parse (a usage error answers before the
/// store opens), open the store read-only, run; the exit code.
fn run_read(verb: &str, args: &[String]) -> i32 {
    let cmd = match parse_read(verb, args) {
        Ok(c) => c,
        Err(u) => return Out::usage_error(usage_of(verb), u).emit(),
    };
    let path = kludge_storage::default_db_path();
    match SqliteStore::open_read_only(&path) {
        Ok(db) => exec_read(&db, cmd).emit(),
        Err(e) => Out::failure(format!("no store to read ({e})")).emit(),
    }
}

/// What a command needs before it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Confirm {
    /// Nothing: not destructive.
    No,
    /// `--yes`, or `y` typed at a terminal.
    Yes,
    /// `--yes`, or this exact text typed at a terminal.
    TypeName(String),
    /// Never (without a flag the op lacks).
    Refuse(String),
}

/// True for the tables `drop` protects.
pub(crate) fn is_protected(table: &str) -> bool {
    PROTECTED.contains(&table)
}

/// The confirmation `op` needs; `rows` is the table's row count (for
/// `drop`). Pure - the CLI's rules in one place.
pub(crate) fn confirm_needed(op: &DbOp, rows: usize) -> Confirm {
    match op {
        DbOp::Compact { .. } => Confirm::No,
        DbOp::Drop { table, force } if is_protected(table) && !force => Confirm::Refuse(format!(
            "`{table}` holds your {} - drop it with --force (export a bundle first: `kludge config bundle export`)",
            if table == DOCS_TABLE {
                "config documents"
            } else {
                "profiles"
            }
        )),
        DbOp::Drop { table, .. } if rows > 0 => Confirm::TypeName(table.clone()),
        DbOp::Drop { .. }
        | DbOp::Delete { .. }
        | DbOp::ClearHistory { .. }
        | DbOp::ClearIndex
        | DbOp::Vacuum => Confirm::Yes,
    }
}

/// Whether to go ahead: `yes` is `--yes`, `tty` whether stdin is a
/// terminal, `answer` what was typed there (asked only when needed).
pub(crate) fn confirmed(
    c: &Confirm,
    yes: bool,
    tty: bool,
    answer: impl FnOnce(&str) -> Option<String>,
) -> Result<bool, String> {
    let want = match c {
        Confirm::No => return Ok(true),
        Confirm::Refuse(why) => return Err(why.clone()),
        _ if yes => return Ok(true),
        _ if !tty => return Err("not a terminal: pass --yes to go ahead".into()),
        Confirm::Yes => "y",
        Confirm::TypeName(n) => n.as_str(),
    };
    let prompt = match c {
        Confirm::TypeName(n) => format!("type `{n}` to go ahead: "),
        _ => "go ahead? [y/N] ".to_string(),
    };
    let got = answer(&prompt).unwrap_or_default();
    let got = got.trim();
    Ok(got == want || (want == "y" && got.eq_ignore_ascii_case("yes")))
}

/// `1.2 KiB` / `3.4 MiB`.
pub(crate) fn human_bytes(b: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut v = b as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{b} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

/// `db list`: table, rows, size; then the total.
/// `vec`, when given, adds each vector table's dimension and the model
/// that wrote it (`(768-dim, nomic-embed-text)`; `unknown` for a table
/// written before the record existed).
pub(crate) fn list_lines(
    kv: &dyn KvStore,
    vec: Option<&dyn kludge_storage::VectorStore>,
) -> Result<Vec<String>, String> {
    let stats = kv.tables_with_stats()?;
    let vectors = match vec {
        Some(v) => kludge_storage::vec_meta::vector_tables(kv, v)?,
        None => Vec::new(),
    };
    let w = stats.iter().map(|t| t.name.len()).max().unwrap_or(5).max(5);
    let mut out = vec![format!("{:<w$}  {:>9}  {:>10}", "TABLE", "ROWS", "SIZE")];
    let (mut rows, mut bytes) = (0usize, 0u64);
    for t in &stats {
        rows += t.rows;
        bytes += t.bytes_on_disk.unwrap_or(0);
        let mark = if is_protected(&t.name) {
            "  (config)".to_string()
        } else if let Some(v) = vectors.iter().find(|v| v.table == t.name) {
            match v.reembed_progress() {
                Some((done, total)) => format!(
                    "  ({}-dim, {}, re-embedding {done}/{total})",
                    v.dim,
                    v.model_label()
                ),
                None => format!("  ({}-dim, {})", v.dim, v.model_label()),
            }
        } else {
            String::new()
        };
        out.push(format!(
            "{:<w$}  {:>9}  {:>10}{mark}",
            t.name,
            t.rows,
            t.bytes_on_disk
                .map(human_bytes)
                .unwrap_or_else(|| "-".into())
        ));
    }
    // A vector table a re-embed dropped and has not recreated yet.
    for v in vectors
        .iter()
        .filter(|v| !stats.iter().any(|t| t.name == v.table))
    {
        if let Some((done, total)) = v.reembed_progress() {
            out.push(format!(
                "{:<w$}  {:>9}  {:>10}  (dropped, {}, re-embedding {done}/{total})",
                v.table,
                v.rows,
                "-",
                v.model_label()
            ));
        }
    }
    out.push(format!(
        "{:<w$}  {:>9}  {:>10}",
        format!("total ({} tables)", stats.len()),
        rows,
        human_bytes(bytes)
    ));
    let orphans = kv.orphans()?;
    if !orphans.is_empty() {
        out.push(format!(
            "{} leftover(s) of tables that are gone: {} (`kludge db vacuum`)",
            orphans.len(),
            orphans.join(", ")
        ));
    }
    Ok(out)
}

/// `db list`'s tail for the SQLite store: the full-text indexes (derived
/// from their tables, so not droppable) and the file's size.
pub(crate) fn file_lines(db: &kludge_storage::SqliteStore) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for (name, rows, bytes) in db.text_index_stats()? {
        out.push(format!(
            "{name}: {rows} row(s), {} of text (full-text index)",
            human_bytes(bytes)
        ));
    }
    if let Some(p) = db.path() {
        out.push(format!(
            "{}: {} on disk (with its write-ahead log)",
            p.display(),
            human_bytes(db.size_on_disk())
        ));
        // 7.0: `store: encrypted (SQLCipher <ver>, key: Keychain
        // dev.dhishumb.kludge/<account>)`; no --json change.
        out.push(db.encryption_line());
    }
    Ok(out)
}

fn history_groups(table: &str) -> bool {
    table != HTTP_HISTORY_TABLE
}

/// Per table, the keys of the rows to delete.
pub(crate) type Victims = Vec<(&'static str, Vec<Vec<u8>>)>;

/// The history rows `clear-history` would delete, per table: every row
/// beyond the newest `keep` per document / profile (keys `<name>/<ms>`),
/// or of the whole HTTP log (keys big-endian ms).
pub(crate) fn history_victims(
    kv: &dyn KvStore,
    which: Option<&str>,
    keep: usize,
) -> Result<Victims, String> {
    let tables: Vec<&'static str> = match which {
        None => vec![HISTORY_TABLE, ENV_HISTORY_TABLE, HTTP_HISTORY_TABLE],
        Some("config") => vec![HISTORY_TABLE],
        Some("profiles") => vec![ENV_HISTORY_TABLE],
        Some("http") => vec![HTTP_HISTORY_TABLE],
        Some(w) => return Err(format!("unknown history `{w}` (config, profiles or http)")),
    };
    let mut out = Vec::new();
    for t in tables {
        let mut keys = kv.iter_keys(t, 0, usize::MAX)?;
        let mut victims = Vec::new();
        if history_groups(t) {
            let mut groups: std::collections::BTreeMap<String, Vec<(u64, Vec<u8>)>> =
                Default::default();
            for k in keys {
                let s = String::from_utf8_lossy(&k).into_owned();
                let Some((name, ms)) = s.rsplit_once('/') else {
                    continue;
                };
                let Ok(ms) = ms.parse::<u64>() else { continue };
                groups.entry(name.to_string()).or_default().push((ms, k));
            }
            for (_, mut rows) in groups {
                rows.sort_by_key(|(ms, _)| std::cmp::Reverse(*ms));
                victims.extend(rows.into_iter().skip(keep).map(|(_, k)| k));
            }
        } else {
            keys.sort();
            let n = keys.len().saturating_sub(keep);
            victims.extend(keys.into_iter().take(n));
        }
        out.push((t, victims));
    }
    Ok(out)
}

fn index_tables(kv: &dyn KvStore) -> Result<Vec<String>, String> {
    Ok(kv
        .tables()?
        .into_iter()
        .filter(|t| {
            kludge_agents::index::INDEX_TABLES.contains(&t.as_str())
                || INDEX_PREFIXES.iter().any(|p| t.starts_with(p))
        })
        .collect())
}

fn compact_line(r: &CompactReport) -> String {
    match (r.bytes_before, r.bytes_after) {
        (Some(b), Some(a)) => format!(
            "compacted `{}`: {} -> {} ({} free page(s) released)",
            r.table,
            human_bytes(b),
            human_bytes(a),
            r.versions_removed
        ),
        _ => format!("compacted `{}`", r.table),
    }
}

/// What `op` will do, for the line printed before the confirmation.
pub(crate) fn describe(kv: &dyn KvStore, op: &DbOp) -> Result<String, String> {
    Ok(match op {
        DbOp::Delete {
            table,
            key,
            prefix: false,
        } => {
            format!("delete row `{key}` from `{table}`")
        }
        DbOp::Delete {
            table,
            key,
            prefix: true,
        } => {
            let n = kv
                .iter_keys(table, 0, usize::MAX)?
                .iter()
                .filter(|k| k.starts_with(key.as_bytes()))
                .count();
            format!("delete {n} row(s) whose key starts with `{key}` from `{table}`")
        }
        DbOp::Drop { table, .. } => {
            let rows = kv.len(table)?;
            format!("drop table `{table}` ({rows} row(s))")
        }
        DbOp::Compact { table: Some(t) } => format!("compact `{t}`"),
        DbOp::Compact { table: None } => "compact the database (VACUUM)".into(),
        DbOp::ClearHistory { which, keep } => {
            let v = history_victims(kv, which.as_deref(), *keep)?;
            let parts: Vec<String> = v
                .iter()
                .map(|(t, k)| format!("{} from `{t}`", k.len()))
                .collect();
            format!(
                "delete history rows beyond the newest {keep}: {}",
                parts.join(", ")
            )
        }
        DbOp::ClearIndex => {
            let ts = index_tables(kv)?;
            let rows: usize = ts.iter().map(|t| kv.len(t).unwrap_or(0)).sum();
            format!(
                "empty the coder index ({rows} row(s) in {}); `!index` rebuilds it",
                if ts.is_empty() {
                    "no tables".to_string()
                } else {
                    ts.join(", ")
                }
            )
        }
        DbOp::Vacuum => {
            let o = kv.orphans()?;
            format!(
                "remove {} leftover(s) of tables that are gone{}",
                o.len(),
                if o.is_empty() {
                    String::new()
                } else {
                    format!(": {}", o.join(", "))
                }
            )
        }
    })
}

/// Run `op` against `kv` and say what happened. The one place the
/// writes happen - the server's `DbOp` handler and the no-server CLI both
/// call it - so the protections hold whoever asks.
pub(crate) fn perform(kv: &dyn KvStore, op: &DbOp) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    // Stored cloud credentials removed (`kludge cloud logout`, a db
    // delete / drop): once they are gone, the sessions in this process
    // drop their copies.
    let creds = matches!(op, DbOp::Delete { table, .. } | DbOp::Drop { table, .. }
        if table == kludge_storage::CLOUD_CREDS_TABLE);
    match op {
        DbOp::Delete { table, key, prefix } => {
            let n = if *prefix {
                kv.delete_where_prefix(table, key.as_bytes())?
            } else {
                kv.delete_row(table, key.as_bytes())?
            };
            out.push(format!("deleted {n} row(s) from `{table}`"));
            if n > 0 {
                out.push(format!(
                    "the space comes back with `kludge db compact {table}`"
                ));
            }
        }
        DbOp::Drop { table, force } => {
            if let Confirm::Refuse(why) = confirm_needed(op, 0) {
                return Err(why);
            }
            let rows = kv.len(table)?;
            kv.drop_table(table)?;
            out.push(format!(
                "dropped `{table}` ({rows} row(s)){}",
                if *force { " (--force)" } else { "" }
            ));
        }
        DbOp::Compact { table: Some(t) } => out.push(compact_line(&kv.compact(t)?)),
        DbOp::Compact { table: None } => {
            let rs = kv.compact_all()?;
            let (b, a): (u64, u64) = rs.iter().fold((0, 0), |(b, a), r| {
                (
                    b + r.bytes_before.unwrap_or(0),
                    a + r.bytes_after.unwrap_or(0),
                )
            });
            for r in &rs {
                out.push(compact_line(r));
            }
            out.push(format!("total: {} -> {}", human_bytes(b), human_bytes(a)));
        }
        DbOp::ClearHistory { which, keep } => {
            for (t, keys) in history_victims(kv, which.as_deref(), *keep)? {
                for k in &keys {
                    kv.delete(t, k)?;
                }
                out.push(format!("`{t}`: deleted {} row(s)", keys.len()));
                if !keys.is_empty() {
                    out.push(compact_line(&kv.compact(t)?));
                }
            }
        }
        DbOp::ClearIndex => {
            for t in index_tables(kv)? {
                let rows = kv.len(&t)?;
                kv.clear(&t)?;
                out.push(format!("`{t}`: cleared {rows} row(s)"));
                out.push(compact_line(&kv.compact(&t)?));
            }
            if out.is_empty() {
                out.push("no coder index tables".into());
            }
        }
        DbOp::Vacuum => {
            let gone = kv.vacuum_orphans()?;
            out.push(format!("removed {} leftover(s)", gone.len()));
            out.extend(gone.into_iter().map(|n| format!("  {n}")));
        }
    }
    if creds {
        kludge_storage::bump_cloud_creds_generation();
    }
    Ok(out)
}

/// Split `--yes` / `--force` / `--prefix` / `--keep N` off `args`.
struct Flags {
    yes: bool,
    force: bool,
    prefix: bool,
    keep: usize,
    pos: Vec<String>,
}

fn flags(args: &[String]) -> color_eyre::Result<Flags> {
    let mut f = Flags {
        yes: false,
        force: false,
        prefix: false,
        keep: HISTORY_KEEP_DEFAULT,
        pos: Vec::new(),
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--yes" | "-y" => f.yes = true,
            "--force" => f.force = true,
            "--prefix" => f.prefix = true,
            "--keep" => {
                f.keep = it
                    .next()
                    .and_then(|n| n.parse().ok())
                    .ok_or_else(|| eyre!("db: --keep needs a number"))?
            }
            s if s.starts_with("--") => return Err(eyre!("db: unknown flag {s}")),
            _ => f.pos.push(a.clone()),
        }
    }
    Ok(f)
}

pub(crate) fn ask(prompt: &str) -> Option<String> {
    eprint!("{prompt}");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).ok()?;
    Some(line)
}

/// Run `kludge db <args>`.
pub fn run(args: &[String]) -> color_eyre::Result<()> {
    let sub = args.first().map(String::as_str);
    if matches!(sub, None | Some("--help") | Some("-h") | Some("help")) {
        print_help();
        return Ok(());
    }
    if let Some(verb @ ("rows" | "get")) = sub {
        return crate::cli_out::exit(run_read(verb, &args[1..]));
    }
    if let Some(verb @ ("export" | "import")) = sub {
        return crate::cli_out::exit(crate::db_transfer::run(verb, &args[1..]));
    }
    if let Some(verb @ ("seal" | "recover" | "unlock" | "backup")) = sub {
        return crate::cli_out::exit(crate::db_recovery::run(verb, &args[1..]));
    }
    let f = match flags(&args[1..]) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("{e}");
            return crate::cli_out::exit(EXIT_USAGE);
        }
    };
    let pos: Vec<&str> = f.pos.iter().map(String::as_str).collect();
    let op = match (sub, pos.as_slice()) {
        (Some("list"), []) => None,
        (Some("delete"), [table, key]) => Some(DbOp::Delete {
            table: table.to_string(),
            key: key.to_string(),
            prefix: f.prefix,
        }),
        (Some("drop"), [table]) => Some(DbOp::Drop {
            table: table.to_string(),
            force: f.force,
        }),
        (Some("compact"), rest) if rest.len() <= 1 => Some(DbOp::Compact {
            table: rest.first().map(|s| s.to_string()),
        }),
        (Some("clear-history"), rest) if rest.len() <= 1 => Some(DbOp::ClearHistory {
            which: rest.first().map(|s| s.to_string()),
            keep: f.keep,
        }),
        (Some("clear-index"), []) => Some(DbOp::ClearIndex),
        (Some("vacuum"), []) => Some(DbOp::Vacuum),
        _ => {
            // A usage error (exit 2); the wording is what callers that
            // feature-detect a verb look for ("unknown").
            print_help();
            eprintln!("db: unknown or malformed subcommand - see above");
            return crate::cli_out::exit(EXIT_USAGE);
        }
    };
    let opened = crate::config_cmd::open_db()?;
    let kv: Arc<dyn KvStore> = opened.kv.clone();
    let Some(op) = op else {
        for l in list_lines(&*kv, Some(opened.vec.as_ref())).map_err(|e| eyre!(e))? {
            println!("{l}");
        }
        for l in file_lines(&opened.sqlite).map_err(|e| eyre!(e))? {
            println!("{l}");
        }
        // 7.1: the recovery blob's state, as `db seal --check` prints it,
        // and a plaintext copy an unfinished upgrade left.
        println!("{}", crate::db_recovery::list_line(&opened.db));
        if let Some(l) = kludge_storage::upgrade::rollback_leftover_line(&opened.db) {
            println!("{l}");
        }
        // 7.1.1: an older kludge's plaintext leftovers, named, never removed.
        for l in crate::legacy_store::leftover_lines() {
            println!("{l}");
        }
        return Ok(());
    };
    let rows = match &op {
        DbOp::Drop { table, .. } => kv.len(table).map_err(|e| eyre!(e))?,
        _ => 0,
    };
    let need = confirm_needed(&op, rows);
    if need != Confirm::No {
        eprintln!("db: will {}", describe(&*kv, &op).map_err(|e| eyre!(e))?);
    }
    let tty = std::io::stdin().is_terminal();
    if !confirmed(&need, f.yes, tty, ask).map_err(|e| eyre!("db: {e}"))? {
        eprintln!("db: nothing done");
        return Ok(());
    }
    let lines = if crate::server::server_running() {
        drop(kv);
        drop(opened);
        crate::client::db_op(op)?
    } else {
        perform(&*kv, &op).map_err(|e| eyre!("db: {e}"))?
    };
    for l in lines {
        println!("{l}");
    }
    Ok(())
}

fn print_help() {
    eprintln!(
        "kludge db - look after the store (~/.kludge/kludge.db, $KLUDGE_DB_PATH)\n\
         \n\
         USAGE:\n  \
             kludge db list                        Tables: rows, bytes; the full-text\n                                        indexes; the file's size.\n  \
             kludge db rows <table> [--prefix <key>] [-n 200] [--after <key>] [--json]\n                                        Rows in key order: key, bytes, a one-line\n                                        preview (secrets masked); `next: <key>`\n                                        when more follow (pass it to --after).\n  \
             kludge db get <table> <key> [--reveal] [--json]\n                                        One row's value (secrets masked unless\n                                        --reveal). rows / get read the file\n                                        read-only, never through the server.\n  \
             kludge db delete <table> <key> [--prefix]\n                                        Delete a row (every row whose key starts\n                                        with <key>, with --prefix).\n  \
             kludge db drop <table> [--force]      Drop a table. A table with rows needs its\n                                        name typed; config/docs and env/profiles\n                                        need --force.\n  \
             kludge db compact [table]             Give the space deleted rows held back to\n                                        the file system (no table: VACUUM).\n  \
             kludge db clear-history [config|profiles|http] [--keep N]\n                                        Keep the newest N (5) history rows per\n                                        document / profile / of the HTTP log.\n  \
             kludge db clear-index                 Empty the coder index (`!index` rebuilds).\n  \
             kludge db vacuum                      Remove leftovers of tables that are gone.\n  \
             kludge db export <file> [--json]      The store re-encrypted under a passphrase,\n                                        for `db import` on a new Mac (the\n                                        Keychain key never leaves this one).\n  \
             kludge db import <file> [--replace] [--json]\n                                        Re-encrypt an export under this Mac's key\n                                        (server stopped; --replace keeps the old\n                                        store as kludge.db.before-import-<stamp>).\n  \
             kludge db seal [--check] [--json]     Seal the store's key to the recovery key\n                                        (~/.config/dhishumb/recovery.pub) as\n                                        db-key.age; --check only reports.\n  \
             kludge db recover [--json]            Open db-key.age with the age secret key\n                                        (asked, or one stdin line) and put the\n                                        key in this Mac's Keychain (server\n                                        stopped).\n  \
             kludge db unlock [--json]             Read the store key here, where macOS may\n                                        ask once after an upgrade (Always Allow);\n                                        the server never waits on that prompt.\n                                        --dry-run | --no-migrate | --keep-rollback\n                                        | --drop-rollback: the upgrade's steps.\n  \
             kludge db backup --tag <t> [--keep 2] [--json]\n                                        kludge.db.pre-<t>, encrypted, checked.\n\
         \n\
         Destructive commands print what they will do, then need `y` typed (a\n\
         terminal) or --yes (a script). With a server running they run through\n\
         it, so every session sees the result."
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drop_op(t: &str, force: bool) -> DbOp {
        DbOp::Drop {
            table: t.into(),
            force,
        }
    }

    #[test]
    fn confirm_rules() {
        assert_eq!(
            confirm_needed(&DbOp::Compact { table: None }, 0),
            Confirm::No
        );
        assert_eq!(
            confirm_needed(
                &DbOp::Delete {
                    table: "t".into(),
                    key: "k".into(),
                    prefix: true
                },
                0
            ),
            Confirm::Yes
        );
        assert_eq!(confirm_needed(&drop_op("t", false), 0), Confirm::Yes);
        assert_eq!(
            confirm_needed(&drop_op("t", false), 3),
            Confirm::TypeName("t".into())
        );
        for t in PROTECTED {
            assert!(matches!(
                confirm_needed(&drop_op(t, false), 0),
                Confirm::Refuse(m) if m.contains("--force")
            ));
            assert_eq!(
                confirm_needed(&drop_op(t, true), 2),
                Confirm::TypeName(t.to_string()),
                "--force still wants the name typed"
            );
        }
        for op in [
            DbOp::ClearHistory {
                which: None,
                keep: 5,
            },
            DbOp::ClearIndex,
            DbOp::Vacuum,
        ] {
            assert_eq!(confirm_needed(&op, 0), Confirm::Yes);
        }
    }

    #[test]
    fn confirmation_answers() {
        let never = |_: &str| -> Option<String> { panic!("asked") };
        assert_eq!(confirmed(&Confirm::No, false, false, never), Ok(true));
        assert!(confirmed(&Confirm::Refuse("no".into()), true, true, never).is_err());
        assert_eq!(confirmed(&Confirm::Yes, true, false, never), Ok(true));
        assert_eq!(
            confirmed(&Confirm::TypeName("t".into()), true, false, never),
            Ok(true),
            "--yes answers every prompt"
        );
        assert!(
            confirmed(&Confirm::Yes, false, false, never)
                .unwrap_err()
                .contains("--yes"),
            "no terminal and no --yes: refused, nothing asked"
        );
        let say = |s: &'static str| move |_: &str| Some(format!("{s}\n"));
        assert_eq!(confirmed(&Confirm::Yes, false, true, say("y")), Ok(true));
        assert_eq!(confirmed(&Confirm::Yes, false, true, say("YES")), Ok(true));
        assert_eq!(confirmed(&Confirm::Yes, false, true, say("n")), Ok(false));
        assert_eq!(confirmed(&Confirm::Yes, false, true, say("")), Ok(false));
        let name = Confirm::TypeName("http/history".into());
        assert_eq!(confirmed(&name, false, true, say("y")), Ok(false));
        assert_eq!(confirmed(&name, false, true, say("http/history")), Ok(true));
    }

    fn kv(tag: &str) -> (Arc<dyn KvStore>, std::path::PathBuf) {
        crate::config_hub::tests::temp_store(tag)
    }

    #[test]
    fn perform_refuses_protected_drops_and_runs_the_rest() {
        let (kv, dir) = kv("db-perform");
        kv.put(DOCS_TABLE, b"config", b"[editor]\n").unwrap();
        kv.put("scratch", b"a/1", b"x").unwrap();
        kv.put("scratch", b"a/2", b"x").unwrap();
        kv.put("scratch", b"b/1", b"x").unwrap();
        assert!(
            perform(&*kv, &drop_op(DOCS_TABLE, false))
                .unwrap_err()
                .contains("--force")
        );
        assert_eq!(kv.len(DOCS_TABLE).unwrap(), 1, "still there");
        let d = describe(
            &*kv,
            &DbOp::Delete {
                table: "scratch".into(),
                key: "a/".into(),
                prefix: true,
            },
        )
        .unwrap();
        assert!(d.contains("delete 2 row(s)"), "{d}");
        let l = perform(
            &*kv,
            &DbOp::Delete {
                table: "scratch".into(),
                key: "a/".into(),
                prefix: true,
            },
        )
        .unwrap();
        assert_eq!(l[0], "deleted 2 row(s) from `scratch`");
        let l = perform(&*kv, &DbOp::Compact { table: None }).unwrap();
        assert!(l.last().unwrap().starts_with("total:"), "{l:?}");
        let l = perform(&*kv, &drop_op("scratch", false)).unwrap();
        assert_eq!(l[0], "dropped `scratch` (1 row(s))");
        assert!(!kv.tables().unwrap().contains(&"scratch".to_string()));
        let lines = list_lines(&*kv, None).unwrap();
        assert!(lines[0].starts_with("TABLE"));
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("config/docs") && l.ends_with("(config)"))
        );
        assert!(lines.iter().any(|l| l.starts_with("total (")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `db list` puts each vector table's dimension and model beside it;
    /// a table with no record reads `unknown`.
    #[test]
    fn list_names_each_vector_tables_dim_and_model() {
        use kludge_storage::{VectorRow, VectorStore};
        let dir = crate::search::test_dir("db-list-vec");
        let db = Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap());
        let row = |dim: usize| VectorRow {
            id: "a".into(),
            embedding: vec![0.5; dim],
            payload: serde_json::json!({"title": "a"}),
        };
        db.upsert(kludge_storage::NOTES_TABLE, &[row(768)]).unwrap();
        db.upsert(kludge_storage::CODER_CHUNKS_TABLE, &[row(384)])
            .unwrap();
        kludge_storage::vec_meta::record(
            db.as_ref(),
            kludge_storage::CODER_CHUNKS_TABLE,
            &kludge_storage::VecIdentity::new("bundled", "bge-small-en-v1.5", 384),
        )
        .unwrap();
        let lines = list_lines(db.as_ref(), Some(db.as_ref())).unwrap();
        let line = |t: &str| {
            lines
                .iter()
                .find(|l| l.starts_with(t))
                .cloned()
                .unwrap_or_default()
        };
        assert!(
            line("notes/items").ends_with("  (768-dim, unknown)"),
            "{lines:?}"
        );
        assert!(
            line("coder/index/chunks").ends_with("  (384-dim, bge-small-en-v1.5)"),
            "{lines:?}"
        );
        // A rebuild in progress: its rows of the recorded total; dropped
        // and not recreated, still listed.
        let rebuild = kludge_storage::vec_meta::Reembed {
            total: 302,
            old: None,
            backend: "bundled".into(),
            model: "bge-small-en-v1.5".into(),
            roots: vec!["/r".into()],
        };
        kludge_storage::vec_meta::record_reembed(
            db.as_ref(),
            kludge_storage::CODER_CHUNKS_TABLE,
            &rebuild,
        )
        .unwrap();
        let lines = list_lines(db.as_ref(), Some(db.as_ref())).unwrap();
        assert!(
            lines.iter().any(|l| l.starts_with("coder/index/chunks")
                && l.ends_with("  (384-dim, bge-small-en-v1.5, re-embedding 1/302)")),
            "{lines:?}"
        );
        kludge_storage::KvStore::drop_table(db.as_ref(), kludge_storage::CODER_CHUNKS_TABLE)
            .unwrap();
        kludge_storage::vec_meta::record_reembed(
            db.as_ref(),
            kludge_storage::CODER_CHUNKS_TABLE,
            &rebuild,
        )
        .unwrap();
        let lines = list_lines(db.as_ref(), Some(db.as_ref())).unwrap();
        assert!(
            lines.iter().any(|l| l.starts_with("coder/index/chunks")
                && l.ends_with("(dropped, bge-small-en-v1.5, re-embedding 0/302)")),
            "{lines:?}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn clear_history_keeps_the_newest_n_per_document() {
        let (kv, dir) = kv("db-history");
        for ms in 1..=8u64 {
            kv.put(HISTORY_TABLE, format!("config/{ms}").as_bytes(), b"t")
                .unwrap();
        }
        for ms in 1..=3u64 {
            kv.put(HISTORY_TABLE, format!("profile:work/{ms}").as_bytes(), b"t")
                .unwrap();
        }
        for ms in 1..=7u64 {
            kv.put(HTTP_HISTORY_TABLE, &ms.to_be_bytes(), b"{}")
                .unwrap();
        }
        let op = DbOp::ClearHistory {
            which: None,
            keep: 5,
        };
        let d = describe(&*kv, &op).unwrap();
        assert!(d.contains("3 from `config/history`"), "{d}");
        assert!(d.contains("2 from `http/history`"), "{d}");
        perform(&*kv, &op).unwrap();
        let mut left: Vec<String> = kv
            .iter_keys(HISTORY_TABLE, 0, usize::MAX)
            .unwrap()
            .into_iter()
            .map(|k| String::from_utf8(k).unwrap())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                "config/4",
                "config/5",
                "config/6",
                "config/7",
                "config/8",
                "profile:work/1",
                "profile:work/2",
                "profile:work/3"
            ]
        );
        let mut http = kv.iter_keys(HTTP_HISTORY_TABLE, 0, usize::MAX).unwrap();
        http.sort();
        assert_eq!(
            http.first().unwrap(),
            &3u64.to_be_bytes().to_vec(),
            "oldest two went"
        );
        assert_eq!(http.len(), 5);
        assert!(history_victims(&*kv, Some("bogus"), 5).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn bytes_read_as_people_write_them() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(1536), "1.5 KiB");
        assert_eq!(human_bytes(3 * 1024 * 1024), "3.0 MiB");
    }

    /// `clear-index` empties the 5.0 tables too (`kg/*`), and the
    /// full-text indexes over them go with them.
    #[test]
    fn clear_index_empties_the_kg_tables() {
        let dir = crate::search::test_dir("db-clear-kg");
        let db = Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap());
        let ix = kludge_agents::index::Index::new(
            db.clone(),
            db.clone(),
            Arc::new(kludge_kg::HashEmbedder),
            Default::default(),
        );
        let root = crate::search::test_dir("db-clear-kg-repo");
        std::fs::write(
            root.join("a.py"),
            "def load_user(uid):\n    return uid\n\n\ndef main():\n    return load_user(1)\n",
        )
        .unwrap();
        std::fs::write(root.join("b.py"), "from a import load_user\nload_user(2)\n").unwrap();
        ix.index_repo(&root).unwrap();
        let kv: Arc<dyn KvStore> = db.clone();
        assert!(kv.len("kg/symbols").unwrap() > 0);
        let lines = perform(kv.as_ref(), &DbOp::ClearIndex).unwrap();
        for t in kludge_agents::index::INDEX_TABLES {
            assert_eq!(kv.len(t).unwrap_or(0), 0, "{t}: {lines:?}");
        }
        assert!(
            lines.iter().any(|l| l.starts_with("`kg/symbols`: cleared")),
            "{lines:?}"
        );
        let ts = kv.text_search().unwrap();
        assert!(ts.search("kg/symbols", "load_user", 5).unwrap().is_empty());
        assert!(ts.search("kg/chunks", "load_user", 5).unwrap().is_empty());
    }

    /// `rows` / `get` over a temp store: the rows written through a
    /// writable handle, read through a read-only one as the CLI does.
    struct ReadFixture {
        dir: std::path::PathBuf,
        ro: SqliteStore,
    }

    impl ReadFixture {
        fn new(tag: &str, fill: impl FnOnce(&SqliteStore)) -> Self {
            let dir = crate::search::test_dir(tag);
            let db = SqliteStore::open(dir.join("kludge.db")).unwrap();
            fill(&db);
            drop(db);
            let ro = SqliteStore::open_read_only(dir.join("kludge.db")).unwrap();
            Self { dir, ro }
        }

        /// `kludge db <args>` (a `rows` / `get`), in-process.
        fn run(&self, args: &[&str]) -> Out {
            let words: Vec<String> = args[1..].iter().map(|s| s.to_string()).collect();
            match parse_read(args[0], &words) {
                Ok(c) => exec_read(&self.ro, c),
                Err(u) => Out::usage_error(usage_of(args[0]), u),
            }
        }

        fn json(&self, args: &[&str]) -> serde_json::Value {
            let mut a = args.to_vec();
            a.push("--json");
            let out = self.run(&a);
            assert_eq!(out.code(), 0, "{a:?}: {:?}", out.notes);
            serde_json::from_str(&out.stdout).unwrap()
        }
    }

    impl Drop for ReadFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn keys_of(v: &serde_json::Value) -> Vec<String> {
        v["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["key"].as_str().unwrap().to_string())
            .collect()
    }

    /// `-n 2` then `--after <next>` covers every row once, in key order;
    /// `next` is null on the last page; `--prefix` filters; the text form
    /// ends with `next: <key>` while more follow.
    #[test]
    fn rows_pages_in_key_order() {
        let fx = ReadFixture::new("db-rows-page", |db| {
            for k in ["b/2", "a/1", "b/1", "c", "a/2"] {
                db.put("scratch", k.as_bytes(), b"{\"v\":1}").unwrap();
            }
            db.put("scratch", &7u64.to_be_bytes(), b"t").unwrap();
        });
        let mut seen = Vec::new();
        let mut after: Option<String> = None;
        loop {
            let mut args = vec!["rows", "scratch", "-n", "2"];
            if let Some(a) = &after {
                args.extend(["--after", a.as_str()]);
            }
            let v = fx.json(&args);
            assert_eq!(v["table"], "scratch");
            let keys = keys_of(&v);
            assert!(keys.len() <= 2);
            seen.extend(keys.clone());
            match v["next"].as_str() {
                Some(n) => {
                    assert_eq!(Some(n), keys.last().map(String::as_str));
                    after = Some(n.to_string());
                }
                None => break,
            }
        }
        assert_eq!(
            seen,
            ["hex:0000000000000007", "a/1", "a/2", "b/1", "b/2", "c"],
            "every row once, memcmp order (a binary key as hex)"
        );
        let v = fx.json(&["rows", "scratch", "--prefix", "b/"]);
        assert_eq!(keys_of(&v), ["b/1", "b/2"]);
        assert!(v["next"].is_null());
        let v = fx.json(&["rows", "scratch", "--prefix", "hex:00"]);
        assert_eq!(keys_of(&v), ["hex:0000000000000007"]);
        let out = fx.run(&["rows", "scratch", "-n", "2"]);
        assert_eq!(
            out.stdout,
            "hex:0000000000000007  1  t\na/1                   7  {\"v\":1}\nnext: a/1\n"
        );
        assert_eq!(fx.run(&["rows", "scratch", "--after", "c"]).stdout, "");
        // The hex key reads back.
        let v = fx.json(&["get", "scratch", "hex:0000000000000007"]);
        assert_eq!(v["value"], "t");
        // Usage: exit 2 with the verb's help.
        for bad in [
            &["rows"][..],
            &["rows", "scratch", "-n", "0"],
            &["rows", "scratch", "--bogus"],
            &["rows", "scratch", "--after"],
            &["get", "scratch"],
            &["get", "scratch", "a/1", "extra"],
        ] {
            let out = fx.run(bad);
            assert_eq!(out.code(), EXIT_USAGE, "{bad:?}");
            assert!(out.notes.join("\n").contains("kludge db "), "{bad:?}");
        }
    }

    /// The preview is the value on one line (whitespace runs one space),
    /// at most 120 characters with an ASCII `...`.
    #[test]
    fn rows_preview_is_one_line_and_capped() {
        let long = format!("line one\n\n\tline   two {}", "x".repeat(300));
        let fx = ReadFixture::new("db-rows-preview", |db| {
            db.put("t", b"long", long.as_bytes()).unwrap();
            db.put("t", b"short", b"a\nb").unwrap();
            db.put("t", b"json", b"{\n  \"a\": [1,\n 2]\n}").unwrap();
            db.put("t", b"bin", &[0xff, 0, 1]).unwrap();
        });
        let v = fx.json(&["rows", "t"]);
        let rows = v["rows"].as_array().unwrap();
        let preview = |k: &str| {
            rows.iter().find(|r| r["key"] == k).unwrap()["preview"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let p = preview("long");
        assert_eq!(p.chars().count(), PREVIEW_CHARS);
        assert!(
            p.starts_with("line one line two xxx") && p.ends_with("..."),
            "{p}"
        );
        assert!(!p.contains('\n') && !p.contains('\t'));
        assert_eq!(preview("short"), "a b");
        assert_eq!(preview("json"), r#"{"a":[1,2]}"#);
        assert_eq!(preview("bin"), "(binary, 3 bytes)");
        let long_row = rows.iter().find(|r| r["key"] == "long").unwrap();
        assert_eq!(long_row["bytes"], long.len());
        assert_eq!(long_row["masked"], false);
        let text = fx.run(&["rows", "t"]).stdout;
        assert_eq!(text.lines().count(), 4, "{text}");
        assert!(text.lines().all(|l| l.chars().count() < 140), "{text}");
        assert!(text.is_ascii());
        // `get` of a binary value.
        assert_eq!(fx.run(&["get", "t", "bin"]).stdout, "(binary, 3 bytes)\n");
    }

    const PROFILE: &str = r#"{"name":"dev","vars":[{"key":"BASE_URL","value":"http://plain","secret":false},{"key":"PIN","value":"pin-SECRET-1","secret":true}],"env":[{"key":"API_TOKEN","value":"tok-SECRET-2","secret":false},{"key":"DB_PASSWORD","value":"","secret":true}],"cookies":[]}"#;

    fn secret_fixture(tag: &str) -> ReadFixture {
        ReadFixture::new(tag, |db| {
            db.put(
                kludge_storage::CLOUD_CREDS_TABLE,
                b"dev",
                br#"{"access_key_id":"AKIA-SECRET-3","secret_access_key":"sk-SECRET-4","expires_at":1792345678}"#,
            )
            .unwrap();
            db.put(ENV_PROFILES_TABLE, b"dev", PROFILE.as_bytes())
                .unwrap();
            db.put(
                "http/collections",
                b"api",
                br#"{"name":"api","auth":{"kind":"basic","user":"me","password":"pw-SECRET-5"}}"#,
            )
            .unwrap();
        })
    }

    /// A `MASKED_TABLES` table, a profile's flagged secret and its
    /// `is_secret_key` var, and a `password` field elsewhere: no secret
    /// byte in `rows` or `get`, text or JSON, stdout or stderr; `masked`
    /// is true; what is not secret still shows.
    #[test]
    fn secrets_are_masked_in_rows_and_get() {
        let fx = secret_fixture("db-secrets");
        for (table, key, plain) in [
            (kludge_storage::CLOUD_CREDS_TABLE, "dev", "1792345678"),
            (ENV_PROFILES_TABLE, "dev", "http://plain"),
            ("http/collections", "api", "basic"),
        ] {
            for args in [
                vec!["rows", table],
                vec!["rows", table, "--json"],
                vec!["get", table, key],
                vec!["get", table, key, "--json"],
            ] {
                let out = fx.run(&args);
                assert_eq!(out.code(), 0, "{args:?}: {:?}", out.notes);
                let all = format!("{}{}", out.stdout, out.notes.join("\n"));
                assert!(!all.contains("SECRET"), "{args:?}: {all}");
                assert!(all.contains("********"), "{args:?}: {all}");
                // What is not secret shows (a preview may cut before it).
                if args[0] == "get" {
                    assert!(all.contains(plain), "{args:?}: {all}");
                }
            }
            let v = fx.json(&["rows", table]);
            assert_eq!(v["rows"][0]["masked"], true, "{table}");
            let v = fx.json(&["get", table, key]);
            assert_eq!(v["masked"], true, "{table}");
            assert_eq!(v["table"], table);
            assert_eq!(v["key"], key);
            let out = fx.run(&["get", table, key]);
            assert!(out.notes.iter().any(|n| n.contains("--reveal")), "{table}");
        }
        // An empty secret hides nothing.
        let v = fx.json(&["get", ENV_PROFILES_TABLE, "dev"]);
        let shown: serde_json::Value = serde_json::from_str(v["value"].as_str().unwrap()).unwrap();
        assert_eq!(shown["env"][1]["value"], "");
        assert_eq!(shown["vars"][1]["value"], kludge_storage::MASK);
        assert_eq!(shown["env"][0]["value"], kludge_storage::MASK);
    }

    /// `--reveal` shows the stored value, `masked: false`, no note.
    #[test]
    fn get_reveal_shows_the_value() {
        let fx = secret_fixture("db-reveal");
        let v = fx.json(&["get", ENV_PROFILES_TABLE, "dev", "--reveal"]);
        assert_eq!(v["masked"], false);
        assert_eq!(v["bytes"], PROFILE.len());
        let shown: serde_json::Value = serde_json::from_str(v["value"].as_str().unwrap()).unwrap();
        assert_eq!(
            shown,
            serde_json::from_str::<serde_json::Value>(PROFILE).unwrap()
        );
        let out = fx.run(&["get", "http/collections", "api", "--reveal"]);
        assert!(out.stdout.contains("pw-SECRET-5"), "{}", out.stdout);
        assert!(out.notes.is_empty(), "{:?}", out.notes);
        // Pretty JSON, the text as it is.
        assert!(out.stdout.starts_with("{\n  \""), "{}", out.stdout);
    }

    /// An unknown table, a missing key: exit 1, one stderr line, nothing
    /// on stdout.
    #[test]
    fn unknown_table_or_key_exits_1() {
        let fx = secret_fixture("db-unknown");
        for (args, want) in [
            (&["rows", "nope"][..], "no table `nope`"),
            (&["get", "nope", "k"], "no table `nope`"),
            (
                &["get", "http/collections", "missing"],
                "no row `missing` in `http/collections`",
            ),
            (
                &["get", "http/collections", "missing", "--json"],
                "no row `missing`",
            ),
        ] {
            let out = fx.run(args);
            assert_eq!(out.code(), 1, "{args:?}");
            assert_eq!(out.notes.len(), 1, "{args:?}: {:?}", out.notes);
            assert!(out.notes[0].contains(want), "{args:?}: {:?}", out.notes);
            assert!(out.stdout.is_empty());
        }
    }

    /// A full-text index (`db list` shows them) is not a table.
    #[test]
    fn fts_index_is_refused() {
        let fx = secret_fixture("db-fts");
        for args in [
            &["rows", "fts_notes"][..],
            &["get", "fts_http_history", "k"],
        ] {
            let out = fx.run(args);
            assert_eq!(out.code(), 1, "{args:?}");
            assert_eq!(
                out.notes,
                [format!("{} is a full-text index, not a table", args[1])]
            );
        }
    }

    /// A vector table: the key is the row id, the value the payload -
    /// never the embedding.
    #[test]
    fn vector_table_rows_omit_the_embedding() {
        use kludge_storage::{VectorRow, VectorStore};
        let payload = serde_json::json!({"title": "Sourdough", "body_md": "rye"});
        let fx = ReadFixture::new("db-vector", |db| {
            db.upsert(
                kludge_storage::NOTES_TABLE,
                &[VectorRow {
                    id: "n1".into(),
                    embedding: vec![0.123_456_7, 0.765_432_1, 0.5],
                    payload: payload.clone(),
                }],
            )
            .unwrap();
        });
        let v = fx.json(&["rows", kludge_storage::NOTES_TABLE]);
        assert_eq!(keys_of(&v), ["n1"]);
        let row = &v["rows"][0];
        assert_eq!(row["preview"], payload.to_string());
        assert_eq!(row["bytes"], payload.to_string().len());
        let v = fx.json(&["get", kludge_storage::NOTES_TABLE, "n1"]);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(v["value"].as_str().unwrap()).unwrap(),
            payload
        );
        for out in [
            fx.run(&["rows", kludge_storage::NOTES_TABLE, "--json"]),
            fx.run(&["get", kludge_storage::NOTES_TABLE, "n1", "--reveal"]),
        ] {
            assert!(!out.stdout.contains("0.123") && !out.stdout.contains("embedding"));
        }
    }
}
