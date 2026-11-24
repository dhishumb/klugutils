//! The Kludge source against a fake `kludge` (no process is started).

use std::sync::Mutex;

use super::*;

pub(crate) const HTTP_LS: &str = include_str!("../testdata/kludge-http-ls.json");
pub(crate) const NOTES_LS: &str = include_str!("../testdata/kludge-notes-ls.json");
pub(crate) const KG_SEARCH: &str = include_str!("../testdata/kludge-kg-search.json");
// 3.20.0: `kg show <t> --json` (the shape of Kludge 7.4.0's `show_out`,
// `kg_cmd.rs`; the lines of the search fixture's `main`), and with
// `--notes`.
pub(crate) const KG_SHOW_JSON: &str = include_str!("../testdata/kludge-7.4-kg-show.json");
pub(crate) const KG_SHOW_NOTES_JSON: &str =
    include_str!("../testdata/kludge-7.4-kg-show-notes.json");
pub(crate) const PROFILES: &str = include_str!("../testdata/kludge-profile-list.txt");
pub(crate) const NO_CREDS: &str = include_str!("../testdata/kludge-no-credentials.txt");
pub(crate) const KG_ROOTS: &str = include_str!("../testdata/kludge-kg-roots.json");
pub(crate) const PRESETS: &str = include_str!("../testdata/kludge-http-presets.json");
pub(crate) const TOKEN_PRESET: &str = include_str!("../testdata/kludge-http-token-preset.json");
pub(crate) const LOGIN: &str = include_str!("../testdata/kludge-cloud-login.json");
pub(crate) const SEND_I: &str = include_str!("../testdata/kludge-http-send-i.txt");
// 3.18.0: Kludge 7.2.0's `--json` answers (shapes from `http_cmd.rs` and
// its tests, fake values): a send, providers, a request.
pub(crate) const SEND_JSON: &str = include_str!("../testdata/kludge-7.2-http-send.json");
pub(crate) const SEND_TEXT_JSON: &str = include_str!("../testdata/kludge-7.2-http-send-text.json");
pub(crate) const PROVIDERS: &str = include_str!("../testdata/kludge-7.2-http-providers.json");
pub(crate) const PROVIDERS_SHOW: &str =
    include_str!("../testdata/kludge-7.2-http-providers-show.json");
/// 3.31.0: `http providers save <name> - --json` as the plan pins Kludge
/// 8.4.0's contract (being built): a spec fixture, not a live read.
pub(crate) const PROVIDERS_SAVE_84: &str =
    include_str!("../testdata/kludge-8.4-http-providers-save.json");
pub(crate) const PROVIDERS_NO_CLOUD: &str =
    include_str!("../testdata/kludge-7.2-http-providers-no-cloud-stderr.txt");
pub(crate) const SHOW_JSON: &str = include_str!("../testdata/kludge-7.3-http-show.json");
pub(crate) const HISTORY_LIST: &str = include_str!("../testdata/kludge-6.12-history.json");
pub(crate) const OLD_PRESETS: &str = include_str!("../testdata/kludge-old-http-presets.txt");
pub(crate) const OLD_LOGIN: &str = include_str!("../testdata/kludge-old-cloud-login.txt");
pub(crate) const OLD_TOKEN: &str = include_str!("../testdata/kludge-old-token-preset.txt");
pub(crate) const IMPORT: &str = include_str!("../testdata/kludge-http-import.txt");
pub(crate) const IMPORT_CURL: &str = include_str!("../testdata/kludge-http-import-curl.txt");
pub(crate) const IMPORT_BAD: &str = include_str!("../testdata/kludge-http-import-curl-bad.txt");
pub(crate) const HTTP_RUN: &str = include_str!("../testdata/kludge-http-run.txt");
pub(crate) const OLD_PROFILE: &str = include_str!("../testdata/kludge-old-profile.txt");
pub(crate) const PROFILE_SHOW: &str = include_str!("../testdata/kludge-profile-show.json");
pub(crate) const PROFILE_SHOW_REVEAL: &str =
    include_str!("../testdata/kludge-profile-show-reveal.json");
pub(crate) const PROFILE_SET: &str = include_str!("../testdata/kludge-profile-set.json");
pub(crate) const PROFILE_UNSET: &str = include_str!("../testdata/kludge-profile-unset.json");
// Kludge 6.2.0 on a scratch store, fake values only.
pub(crate) const DB_LIST: &str = include_str!("../testdata/kludge-db-list-6.2.txt");
pub(crate) const DB_ROWS: &str = include_str!("../testdata/kludge-db-rows.json");
pub(crate) const DB_ROWS_AFTER: &str = include_str!("../testdata/kludge-db-rows-after.json");
pub(crate) const DB_ROWS_LAST: &str = include_str!("../testdata/kludge-db-rows-last.json");
pub(crate) const DB_ROWS_HISTORY: &str = include_str!("../testdata/kludge-db-rows-history.json");
pub(crate) const DB_GET: &str = include_str!("../testdata/kludge-db-get.json");
pub(crate) const DB_GET_STDERR: &str = include_str!("../testdata/kludge-db-get-masked-stderr.txt");
pub(crate) const DB_GET_REVEAL: &str = include_str!("../testdata/kludge-db-get-reveal.json");
pub(crate) const DB_GET_HISTORY: &str = include_str!("../testdata/kludge-db-get-history.json");
pub(crate) const DB_NO_ROW: &str = include_str!("../testdata/kludge-db-no-row.txt");
pub(crate) const OLD_DB_ROWS: &str = include_str!("../testdata/kludge-old-db-rows.txt");
pub(crate) const OLD_DB_GET: &str = include_str!("../testdata/kludge-old-db-get.txt");
// 3.11.0: what 6.3.1 and 6.4.0 say to the form's flags (measured on a
// scratch store, fake values only).
pub(crate) const OLD_IMPORT_HELP: &str = include_str!("../testdata/kludge-old-import-help.txt");
pub(crate) const OLD_IMPORT_DRY_RUN: &str =
    include_str!("../testdata/kludge-old-import-dry-run.txt");
pub(crate) const IMPORT_HELP: &str = include_str!("../testdata/kludge-import-help.txt");
pub(crate) const DRY_RUN: &str = include_str!("../testdata/kludge-import-dry-run.json");
pub(crate) const IMPORT_TAKEN: &str = include_str!("../testdata/kludge-import-taken.txt");
pub(crate) const IMPORT_NOT_CURL: &str = include_str!("../testdata/kludge-import-not-curl.txt");
pub(crate) const IMPORT_SLASH: &str =
    include_str!("../testdata/kludge-import-slash-collection.txt");
pub(crate) const IMPORT_EMPTY_FOLDER: &str =
    include_str!("../testdata/kludge-import-empty-folder.txt");
// 3.11.1: the searches. Measured with 6.6.0 on a scratch store (fake
// notes, a scratch repo): `nothing matches`, an embedder that does not
// answer, `kg neighbourhood` with nothing indexed, `ask` and `embeddings`
// unknown (`ask --json` is real since 3.14.0, below).
// 3.12.1: measured with 6.8.0 on a scratch store (fake notes, a fake
// code root; ollama's nomic-embed-text, then llama3.2:1b for a real
// mismatch, a bundled model that is not there for a failed probe): the
// fallback note, a dimension mismatch, a missing model, `embeddings
// check` (text and `--json`), `server status` around a re-embed.
pub(crate) const NOTES_SEARCH: &str = include_str!("../testdata/kludge-notes-search.json");
pub(crate) const NOTES_RELATED: &str = include_str!("../testdata/kludge-notes-related.json");
pub(crate) const KG_SYMBOL: &str = include_str!("../testdata/kludge-kg-symbol.json");
// 3.21.0: a chunk holding the symbol asked for (`symbol_lines`), and a
// chunk in no symbol with no snippet; the Cloud's JSON (fake data).
pub(crate) const KG_CONTAINED: &str = include_str!("../testdata/kludge-kg-search-contained.json");
pub(crate) const S3_GET_JSON: &str = include_str!("../testdata/kludge-s3-get-json.json");
pub(crate) const VALKEY_JSON: &str = include_str!("../testdata/kludge-valkey-get-json.txt");
pub(crate) const VALKEY_STRING: &str = include_str!("../testdata/kludge-valkey-get-string.txt");
pub(crate) const DDB_NESTED: &str = include_str!("../testdata/kludge-ddb-scan-nested.json");
pub(crate) const KG_SEARCH_DOWN: &str = include_str!("../testdata/kludge-kg-search-embed-down.txt");
pub(crate) const RELATED_DOWN: &str =
    include_str!("../testdata/kludge-notes-related-embed-down.txt");
pub(crate) const EMBED_DIMS: &str = include_str!("../testdata/kludge-embed-dims.txt");
pub(crate) const EMBED_NO_MODEL: &str = include_str!("../testdata/kludge-embed-no-model.txt");
pub(crate) const VECTORS_UNAVAILABLE: &str =
    include_str!("../testdata/kludge-vectors-unavailable.txt");
pub(crate) const NEIGHBOURHOOD_EMPTY: &str =
    include_str!("../testdata/kludge-kg-neighbourhood-empty.txt");
pub(crate) const NEIGHBOURHOOD_EMPTY_STDERR: &str =
    include_str!("../testdata/kludge-kg-neighbourhood-empty-stderr.txt");
pub(crate) const NOTHING_MATCHES: &str =
    include_str!("../testdata/kludge-notes-search-nothing.txt");
pub(crate) const OLD_ASK: &str = include_str!("../testdata/kludge-old-ask.txt");
pub(crate) const OLD_EMBEDDINGS: &str = include_str!("../testdata/kludge-old-embeddings-check.txt");
// 3.14.0: Kludge 6.10.0's real `ask` (scratch store, fake notes and code,
// the echo agent; the answer's text chunks rewritten, the sources and
// errors as Kludge printed them).
pub(crate) const ASK_JSONL: &str = include_str!("../testdata/kludge-ask.jsonl");
pub(crate) const ASK_HELP: &str = include_str!("../testdata/kludge-ask-help.txt");
pub(crate) const ASK_USAGE: &str = include_str!("../testdata/kludge-ask-usage.txt");
pub(crate) const ASK_NO_AGENT: &str = include_str!("../testdata/kludge-ask-no-agent.jsonl");
pub(crate) const ASK_NO_AGENT_STDERR: &str =
    include_str!("../testdata/kludge-ask-no-agent-stderr.txt");
pub(crate) const ASK_NOTHING: &str = include_str!("../testdata/kludge-ask-nothing.jsonl");
pub(crate) const ASK_NOTHING_STDERR: &str =
    include_str!("../testdata/kludge-ask-nothing-stderr.txt");
pub(crate) const ASK_FALLBACK_STDERR: &str =
    include_str!("../testdata/kludge-ask-fallback-stderr.txt");
pub(crate) const ASK_ROOTS: &str = include_str!("../testdata/kludge-6.10-kg-roots.json");
pub(crate) const CONFIG_SEARCH: &str = include_str!("../testdata/kludge-config-search.toml");
// Kludge 6.12.0 on a scratch store (fake secrets, a localhost server):
// `http history show` masked and revealed, `ask --dry-run --json`, an
// ask whose code sources carry their root.
pub(crate) const HISTORY_612: &str = include_str!("../testdata/kludge-6.12-history-show.txt");
pub(crate) const HISTORY_612_STDERR: &str =
    include_str!("../testdata/kludge-6.12-history-show-stderr.txt");
pub(crate) const HISTORY_612_REVEAL: &str =
    include_str!("../testdata/kludge-6.12-history-show-reveal.txt");
pub(crate) const ASK_612: &str = include_str!("../testdata/kludge-6.12-ask.jsonl");
pub const DRY_612: (&str, &str) = (
    include_str!("../testdata/kludge-6.12-ask-dry-run.jsonl"),
    "",
);
pub const DRY_612_NO_AGENT: (&str, &str) = (
    include_str!("../testdata/kludge-6.12-ask-dry-run-no-agent.jsonl"),
    include_str!("../testdata/kludge-6.12-ask-dry-run-no-agent-stderr.txt"),
);
pub const DRY_612_MISSING: (&str, &str) = (
    include_str!("../testdata/kludge-6.12-ask-dry-run-missing-agent.jsonl"),
    include_str!("../testdata/kludge-6.12-ask-dry-run-missing-agent-stderr.txt"),
);
// Kludge 6.11.0 on a scratch store: the server's JSON status, a check
// while it re-embeds, the searches' fallback rows.
pub(crate) const STATUS_611: &str = include_str!("../testdata/kludge-6.11-server-status.json");
pub(crate) const STATUS_611_REEMBEDDING: &str =
    include_str!("../testdata/kludge-6.11-server-status-reembedding.json");
pub(crate) const STATUS_611_OFF: &str =
    include_str!("../testdata/kludge-6.11-server-status-off.json");
pub(crate) const CHECK_611_REEMBEDDING: &str =
    include_str!("../testdata/kludge-6.11-embeddings-check-reembedding.json");
pub(crate) const KG_FALLBACK_611: &str =
    include_str!("../testdata/kludge-6.11-kg-search-fallback.json");
pub(crate) const RELATED_FALLBACK_611_JSON: &str =
    include_str!("../testdata/kludge-6.11-notes-related-fallback.json");
pub(crate) const RELATED_FALLBACK_611: &str =
    include_str!("../testdata/kludge-6.11-notes-related-fallback-stderr.txt");
pub(crate) const EMBEDDINGS_CHECK: &str = include_str!("../testdata/kludge-embeddings-check.txt");
pub(crate) const VECTORS_NO_MODEL: &str =
    include_str!("../testdata/kludge-vectors-unavailable-no-model.txt");
pub(crate) const KG_SEARCH_DIMS: &str = include_str!("../testdata/kludge-kg-search-dims.txt");
pub(crate) const KG_SEARCH_UPGRADING: &str =
    include_str!("../testdata/kludge-kg-search-upgrading.txt");
pub(crate) const CHECK_JSON: &str = include_str!("../testdata/kludge-embeddings-check.json");
pub(crate) const CHECK_MISMATCH: &str =
    include_str!("../testdata/kludge-embeddings-check-mismatch.json");
pub(crate) const CHECK_MISMATCH_TEXT: &str =
    include_str!("../testdata/kludge-embeddings-check-mismatch.txt");
pub(crate) const CHECK_FAILED: &str =
    include_str!("../testdata/kludge-embeddings-check-failed.json");
pub(crate) const CHECK_ASSUMED: &str =
    include_str!("../testdata/kludge-embeddings-check-assumed.json");
pub(crate) const OLD_CHECK_JSON: &str =
    include_str!("../testdata/kludge-old-embeddings-check-json.txt");
pub(crate) const STATUS_NOT_RUNNING: &str =
    include_str!("../testdata/kludge-server-status-not-running.txt");
pub(crate) const STATUS_REEMBEDDING: &str =
    include_str!("../testdata/kludge-server-status-reembedding.txt");
pub(crate) const STATUS_REEMBEDDED: &str =
    include_str!("../testdata/kludge-server-status-reembedded.txt");

/// What `embeddings check` the fake has (3.12.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckMode {
    /// 6.6.0: no `embeddings` verb.
    None,
    /// A check without `--json`: its text (a mismatch, exit 1).
    Text,
    /// 6.8.0's `--json`: all ok (exit 0), a mismatch or a failed probe
    /// (exit 1, the JSON on stdout), a table written before 6.8.0.
    Ok,
    Mismatch,
    Failed,
    Assumed,
    /// 6.11.0 while the server re-embeds: `reembedding`, exit 0.
    Reembedding,
}

/// `db rows <table> --prefix <p>`: the table's fixture rows whose key
/// starts with `p`, one page.
pub(crate) fn db_prefix_page(table: &str, p: &str) -> String {
    let pages: &[&str] = if table == "http/history" {
        &[DB_ROWS_HISTORY]
    } else {
        &[DB_ROWS, DB_ROWS_AFTER, DB_ROWS_LAST]
    };
    let rows: Vec<serde_json::Value> = pages
        .iter()
        .flat_map(|j| {
            let v: serde_json::Value = serde_json::from_str(j).unwrap();
            v["rows"].as_array().unwrap().clone()
        })
        .filter(|r| r["key"].as_str().unwrap().starts_with(p))
        .collect();
    serde_json::json!({"table": table, "rows": rows, "next": null}).to_string()
}

/// `db get` of a plain row (nothing masked).
pub(crate) fn db_plain(table: &str, key: &str, value: &str) -> String {
    serde_json::json!({"table": table, "key": key, "value": value, "masked": false,
        "bytes": value.len()})
    .to_string()
}

/// Answers by the call's first words; records every call (and what went
/// to stdin). A `slow` query (and `kg index --all`, and the DB prefix
/// `slow`) waits until it is cancelled (or 2 s). `old`: Kludge 5.17.0,
/// which knows no `http presets`, `cloud login`, `--preset` or `profile
/// show/set/unset`, nor (as 6.0.1) `db rows` and `db get`.
pub struct Fake {
    pub calls: Mutex<Vec<Vec<String>>>,
    pub inputs: Mutex<Vec<(Vec<String>, String)>>,
    pub old: bool,
    /// `http import` as 6.3.1 has it (no `--collection`, `--dry-run`,
    /// `--help`); else the announced flags.
    pub old_import: AtomicBool,
    /// What was imported, as `http ls` rows (listed after the fixture's).
    pub imported: Mutex<Vec<serde_json::Value>>,
    /// Kludge before 6.10.0: no `ask`.
    pub old_ask: AtomicBool,
    /// What `kg roots` lists.
    pub roots: Mutex<&'static str>,
    /// No root is indexed (`kg roots`).
    pub unindexed: AtomicBool,
    pub check: Mutex<CheckMode>,
    /// What `server status` says.
    pub status: Mutex<&'static str>,
    /// Kludge 6.12.0: what `ask --dry-run --json` prints (stdout, stderr;
    /// exit 1 with an `error` line); it masks `http history show` and
    /// its code sources carry `root`. None: 6.10.0, which refuses the
    /// flag.
    pub v612: Mutex<Option<(&'static str, &'static str)>>,
    /// Kludge 7.0.0 with its store closed: every call but `--version`
    /// and a `--help` prints this one line on stderr and exits 1.
    pub closed: Mutex<Option<&'static str>>,
    /// Kludge without the Cloud addon (3.18.0): `http providers` says so.
    pub no_cloud: AtomicBool,
    /// `http send --edit -` refuses the edit (exit 2, Kludge 7.3.0's line).
    pub refuse_edit: AtomicBool,
    /// What `--version` prints ("" as before 3.17.1's fakes: no version,
    /// so queries stay in argv). `kludge-7.1-version.txt`: 7.1.0, whose
    /// searches take `-` and read the query from stdin.
    pub version: Mutex<&'static str>,
    /// Kludge 7.7.0's contract (3.24.0): `http presets --json` lists an
    /// unusable preset with its reason on stderr, `http show --json` has
    /// `edit.auth`.
    pub v77: AtomicBool,
    /// 3.26.0: `http export --out <path>` says these exist (another app
    /// took the name after Pluck looked).
    pub export_taken: Mutex<Vec<String>>,
    /// 3.31.0 (Kludge 8.4.0): the providers with a saved entry, and its
    /// body (`providers show` says `saved`; `providers save` adds one).
    pub provider_entries: Mutex<Vec<(String, String)>>,
    /// `providers save` refuses the name (exit 1, Kludge's line).
    pub refuse_save: AtomicBool,
    /// 3.31.1: S3 has a bucket (`S3_*`) instead of no credentials.
    pub s3: AtomicBool,
    /// 3.32.0: `logs/` holds this many keys instead (0: the two pages
    /// above), `logs/key-00000.json` on, one page without `--all`.
    pub big: std::sync::atomic::AtomicUsize,
    /// 3.33.1: `--version` waits for this to be sent to (or dropped).
    pub version_hold: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

/// 3.32.0: `n` keys under `logs/` (`logs/key-00000.json` on), as
/// `cloud s3 ls --json` prints them.
pub(crate) fn s3_big(n: usize) -> String {
    let v: Vec<serde_json::Value> = (0..n)
        .map(|i| {
            serde_json::json!({"type": "object", "key": format!("logs/key-{i:05}.json"),
                "size": 100 + i % 900, "modified": "2026-11-01T00:00:00Z", "etag": format!("e{i}")})
        })
        .collect();
    serde_json::to_string(&v).unwrap()
}

/// 3.31.1: `cloud s3 ls --json` with `s3` set (the shapes of Kludge's
/// `cloud_cmd/quick.rs`, fake keys): one bucket, its top, and `logs/`
/// over two pages; without `--all` only the first (and Kludge's note).
pub(crate) const S3_BUCKETS: &str = r#"[{"name":"fake-bucket","created":"2026-01-02T03:04:05Z"}]"#;
pub(crate) const S3_TOP: &str = r#"[{"type":"prefix","key":"logs/"},
    {"type":"object","key":"README.md","size":12,"modified":"2026-11-01T00:00:00Z","etag":"e0"}]"#;
pub(crate) const S3_LOGS_PAGE1: &str = r#"[{"type":"prefix","key":"logs/2026/"},
    {"type":"object","key":"logs/app.json","size":10,"modified":"2026-11-01T00:00:00Z","etag":"e1"},
    {"type":"object","key":"logs/abc","size":3,"modified":"2026-11-01T00:00:00Z","etag":"e2"},
    {"type":"object","key":"logs/abbc","size":4,"modified":"2026-11-01T00:00:00Z","etag":"e3"},
    {"type":"object","key":"logs/notes.txt","size":5,"modified":"2026-11-01T00:00:00Z","etag":"e4"}]"#;
pub(crate) const S3_LOGS_PAGE2: &str = r#"[{"type":"prefix","key":"logs/archive.json/"},
    {"type":"object","key":"logs/Report-2026-11.JSON","size":20,"modified":"2026-11-02T00:00:00Z","etag":"e5"},
    {"type":"object","key":"logs/app.json.bak","size":10,"modified":"2026-11-02T00:00:00Z","etag":"e6"}]"#;
pub(crate) const S3_LOGS_2026: &str = r#"[{"type":"object","key":"logs/2026/jan.json","size":7,"modified":"2026-01-31T00:00:00Z","etag":"e7"}]"#;
pub(crate) const S3_ONE_PAGE: &str =
    "cloud s3 ls: one page of s3://fake-bucket/logs/ (--all lists every page)";

/// The entries of a listing whose key starts with `prefix` (3.32.0).
pub(crate) fn s3_starting(all: &str, prefix: &str) -> String {
    let v: Vec<serde_json::Value> = serde_json::from_str(all).unwrap();
    let v: Vec<serde_json::Value> = v
        .into_iter()
        .filter(|e| e["key"].as_str().is_some_and(|k| k.starts_with(prefix)))
        .collect();
    serde_json::to_string(&v).unwrap()
}

/// Both pages of `logs/` as one array (`--all`).
pub(crate) fn s3_logs_all() -> String {
    let mut v: Vec<serde_json::Value> = serde_json::from_str(S3_LOGS_PAGE1).unwrap();
    v.extend(serde_json::from_str::<Vec<serde_json::Value>>(S3_LOGS_PAGE2).unwrap());
    serde_json::to_string(&v).unwrap()
}

/// Kludge 7.7.0's import from a link (its contract, not a live read).
pub const LINK_IMPORT: &str = include_str!("../testdata/kludge-7.7-spec-http-import.json");
pub const PRESETS_77: &str = include_str!("../testdata/kludge-7.7-spec-http-presets.json");
pub const PRESETS_77_STDERR: &str =
    "http presets: preset JWT: set JWT_OAUTH_CLIENT_ID in the HTTP profile\n";
pub const SHOW_77: &str = include_str!("../testdata/kludge-7.7-spec-http-show.json");
/// Exit 3's one line (its words are Pluck's guess; the contract says one
/// stderr line).
pub const LINK_401: &str =
    "kludge: http import: http://localhost:8000/secured/docs answered 401 Unauthorized\n";
/// The token the link tests paste (fake).
pub const PASTED_TOKEN: &str = "fake_pasted_tok_9a8b7c6d5e4f3a2b1c0d";

/// Kludge 8.1.0's flows and export as pinned by Kludge (its plan
/// docs/plans/http-export-and-entries.md, 70213c4 and db28e36): spec
/// fixtures, not a live read (8.1.0 is being built).
pub const ENTRIES_81: &str = include_str!("../testdata/kludge-8.1-spec-http-entries.json");
pub const ENTRIES_DELETE_81: &str =
    include_str!("../testdata/kludge-8.1-spec-http-entries-delete.json");
pub const EXPORT_81: &str = include_str!("../testdata/kludge-8.1-spec-http-export.json");
pub const EXPORT_EXISTS_81: &str =
    include_str!("../testdata/kludge-8.1-spec-http-export-exists-stderr.txt");
/// 3.27.0: `http export --format hurl --json` as Kludge pinned it for
/// 8.2.0 (not yet released): a spec fixture, not a live read.
pub const EXPORT_HURL_82: &str = include_str!("../testdata/kludge-8.2-spec-http-export-hurl.json");
pub const DRY_ENTRY_81: &str =
    include_str!("../testdata/kludge-8.1-spec-http-import-dry-entry.json");
pub const DRY_UNNAMED_81: &str =
    include_str!("../testdata/kludge-8.1-spec-http-import-dry-entry-unnamed.json");
pub const DRY_REQUEST_81: &str =
    include_str!("../testdata/kludge-8.1-spec-http-import-dry-request.json");
pub const IMPORT_ENTRY_81: &str =
    include_str!("../testdata/kludge-8.1-spec-http-import-entry.json");
pub const ENTRY_EXISTS_81: &str =
    include_str!("../testdata/kludge-8.1-spec-http-import-entry-exists-stderr.txt");
pub const SHOW_ENTRY_81: &str = include_str!("../testdata/kludge-8.1-spec-http-show-entry.json");

/// 3.37.0: Kludge 8.9.0's Flows section, live reads of a debug 8.9.0 on
/// a scratch store holding the `flows` collection below.
pub const FLOWS_89: &str = include_str!("../testdata/kludge-8.9-http-flows.json");
pub const FLOW_TARGETS_89: &str = include_str!("../testdata/kludge-8.9-http-flows-targets.json");
pub const FLOW_DELETE_89: &str = include_str!("../testdata/kludge-8.9-http-flows-delete.json");

/// The `flows` collection 8.1.0's tests add to `http ls`.
pub fn flows_collection(f: &Fake) {
    let mut v = f.imported.lock().unwrap();
    for (method, name, url) in [
        ("POST", "executeFlow", "{{BASE}}/executeFlow/{{FLOW_ID}}"),
        ("GET", "previewFlow", "{{BASE}}/previewFlow{{FLOW_ID}}"),
        ("GET", "listFlows", "{{BASE}}/listFlows"),
    ] {
        v.push(serde_json::json!({
            "collection": "flows", "name": name, "method": method,
            "path": format!("flows/{name}"), "url": url
        }));
    }
}

/// The verbs Kludge 7.1.0 reads a `-` query for, and where the `-` is.
pub(crate) fn stdin_query_at(a: &[&str]) -> Option<usize> {
    match a {
        ["notes", "search", "-", ..]
        | ["kg", "search", "-", ..]
        | ["kg", "symbol", "-", ..]
        | ["kg", "show", "-", ..] => Some(2),
        _ => None,
    }
}

impl Fake {
    /// The store did not open (`closed`): exit 1 with its line.
    fn store_closed(&self, args: &[String]) -> Option<(Option<i32>, Result<Output, Failure>)> {
        let line = (*self.closed.lock().unwrap())?;
        if args.iter().any(|a| a == "--version" || a == "--help") {
            return None;
        }
        Some((Some(1), Err(Failure::Exit(line.to_string()))))
    }
}

impl Fake {
    /// `http import --curl - …` with `cmd` on stdin.
    fn import(&self, a: &[&str], cmd: &str) -> (Option<i32>, Result<Output, Failure>) {
        let fail = |code: i32, t: &str| (Some(code), Err(Failure::Exit(t.to_string())));
        let ok = |text: String, stderr: &str| {
            (
                Some(0),
                Ok(Output {
                    text,
                    truncated: false,
                    stderr: stderr.to_string(),
                }),
            )
        };
        let old = self.old_import.load(Ordering::Relaxed);
        if curl_command(cmd).is_none() {
            return if old {
                fail(1, IMPORT_BAD)
            } else {
                fail(2, IMPORT_NOT_CURL)
            };
        }
        let flag = |f: &str| a.iter().position(|x| *x == f).and_then(|i| a.get(i + 1));
        if old {
            if a.len() > 4 {
                return fail(1, OLD_IMPORT_DRY_RUN);
            }
            self.imported.lock().unwrap().push(serde_json::json!({
                "method": "GET", "path": "curl/GET /ping", "url": "http://127.0.0.1:8080/ping"
            }));
            return ok(String::new(), IMPORT_CURL);
        }
        // 3.26.0: Kludge 8.1.0 matches the curl against the collection's
        // requests: `executeFlow/…` is a flow (named `9012`, taken unless
        // `--replace`), `listFlows` one that captures nothing. 3.37.0:
        // Kludge 8.9.0 the same.
        let v = *self.version.lock().unwrap();
        if (v.contains("8.1") || v.contains("8.9")) && flag("--collection").is_some() {
            if a.contains(&"--dry-run") {
                return ok(
                    if cmd.contains("executeFlow") {
                        DRY_ENTRY_81
                    } else if cmd.contains("listFlows") {
                        DRY_UNNAMED_81
                    } else {
                        DRY_REQUEST_81
                    }
                    .to_string(),
                    "",
                );
            }
            if let Some(name) = flag("--entry") {
                let replace = a.contains(&"--replace");
                if *name == "9012" && !replace {
                    return fail(1, ENTRY_EXISTS_81);
                }
                let mut v: serde_json::Value = serde_json::from_str(IMPORT_ENTRY_81).unwrap();
                v["entry"] = (*name).into();
                if cmd.contains("listFlows") {
                    v["matched"] = "flows/listFlows".into();
                }
                v["created"] = (!replace).into();
                v["updated"] = replace.into();
                return ok(v.to_string(), "");
            }
        }
        if a.contains(&"--dry-run") {
            return ok(DRY_RUN.to_string(), "");
        }
        let (Some(c), Some(n)) = (flag("--collection"), flag("--name")) else {
            return fail(2, "http import: usage");
        };
        if c.contains('/') {
            return fail(2, IMPORT_SLASH);
        }
        if flag("--folder").is_some_and(|f| f.contains("//")) {
            return fail(2, IMPORT_EMPTY_FOLDER);
        }
        // A collection is matched ignoring case (`Shop` is `shop`).
        let listed: Vec<serde_json::Value> = serde_json::from_str(&self.http_ls()).unwrap();
        let known = listed.iter().find_map(|r| {
            let c0 = r["path"].as_str()?.split('/').next()?;
            (c0.to_lowercase() == c.to_lowercase()).then(|| c0.to_string())
        });
        let created = known.is_none();
        let c = known.unwrap_or_else(|| c.to_string());
        let c = c.as_str();
        if *n == "taken" && !a.contains(&"--replace") {
            return fail(1, IMPORT_TAKEN);
        }
        let folder = flag("--folder").map(|f| f.to_string());
        let path = match &folder {
            Some(f) => format!("{c}/{f}/{n}"),
            None => format!("{c}/{n}"),
        };
        self.imported.lock().unwrap().push(serde_json::json!({
            "collection": c, "folder": folder, "name": n, "method": "POST", "path": path,
            "url": "https://api.example.test/v1/orders"
        }));
        let answer = serde_json::json!({
            "collection": c, "folder": folder, "name": n, "path": path,
            "created_collection": created
        });
        ok(answer.to_string(), "")
    }

    /// `http ls`: the fixture's requests, then what was imported.
    fn http_ls(&self) -> String {
        let mut v: Vec<serde_json::Value> = serde_json::from_str(HTTP_LS).unwrap();
        v.extend(self.imported.lock().unwrap().iter().cloned());
        serde_json::Value::Array(v).to_string()
    }
}

/// A fake `ply`: `ls` prints `ls`; every call is recorded.
pub struct FakePly {
    pub ls: String,
    pub calls: Mutex<Vec<Vec<String>>>,
}

impl Runner for FakePly {
    fn run(
        &self,
        args: &[String],
        _timeout: Duration,
        _cancel: Option<&AtomicBool>,
    ) -> (Option<i32>, Result<Output, Failure>) {
        self.calls.lock().unwrap().push(args.to_vec());
        (
            Some(0),
            Ok(Output {
                text: self.ls.clone(),
                truncated: false,
                stderr: String::new(),
            }),
        )
    }
}

impl Runner for Fake {
    /// As the real one: stdout and stderr whatever the exit (`run`'s
    /// `Ok` with a code other than 0 is an exit 1 that printed an answer).
    fn stream(
        &self,
        args: &[String],
        input: Option<&[u8]>,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
        sink: &mut dyn FnMut(crate::command::Pipe, &[u8]),
    ) -> (Option<i32>, Result<(), Failure>) {
        use crate::command::Pipe;
        let (code, r) = self.run_in(args, input, timeout, cancel);
        match r {
            Ok(o) => {
                sink(Pipe::Out, o.text.as_bytes());
                sink(Pipe::Err, o.stderr.as_bytes());
                if code == Some(0) {
                    (code, Ok(()))
                } else {
                    (code, Err(Failure::Exit(String::new())))
                }
            }
            Err(Failure::Exit(e)) => {
                sink(Pipe::Err, e.as_bytes());
                (code, Err(Failure::Exit(String::new())))
            }
            Err(f) => (code, Err(f)),
        }
    }

    fn run_in(
        &self,
        args: &[String],
        input: Option<&[u8]>,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> (Option<i32>, Result<Output, Failure>) {
        if let Some(i) = input {
            self.inputs
                .lock()
                .unwrap()
                .push((args.to_vec(), String::from_utf8_lossy(i).into_owned()));
        }
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        if let Some(closed) = self.store_closed(args) {
            self.calls.lock().unwrap().push(args.to_vec());
            return closed;
        }
        // 7.1.0: `-` and the query on stdin answer as the query in argv
        // did; the call is recorded as it was made.
        if let (Some(at), Some(i)) = (stdin_query_at(&a), input)
            && self.version.lock().unwrap().contains("7.1.0")
        {
            let q = String::from_utf8_lossy(i).trim().to_string();
            if q.is_empty() {
                self.calls.lock().unwrap().push(args.to_vec());
                return (
                    Some(2),
                    Err(Failure::Exit("kludge: the query is empty\n".into())),
                );
            }
            let mut as_argv = args.to_vec();
            as_argv[at] = q;
            let r = self.run(&as_argv, timeout, cancel);
            *self.calls.lock().unwrap().last_mut().unwrap() = args.to_vec();
            return r;
        }
        if a.starts_with(&["http", "import", "--curl", "-"]) {
            self.calls.lock().unwrap().push(args.to_vec());
            let cmd = input.map(String::from_utf8_lossy).unwrap_or_default();
            return self.import(&a, &cmd);
        }
        // 3.31.0 (Kludge 8.4.0's contract): the body on stdin, never
        // echoed; an entry there is replaced (its header kept).
        if let ["http", "providers", "save", name, "-", ..] = a.as_slice() {
            self.calls.lock().unwrap().push(args.to_vec());
            let body = input.map(String::from_utf8_lossy).unwrap_or_default();
            if self.refuse_save.load(Ordering::Relaxed) {
                return (
                    Some(1),
                    Err(Failure::Exit(format!(
                        "http providers: provider {name}: not a provider\n"
                    ))),
                );
            }
            if body.trim().is_empty() {
                return (
                    Some(2),
                    Err(Failure::Exit(
                        "kludge: http providers save: the body is empty\n".into(),
                    )),
                );
            }
            let mut entries = self.provider_entries.lock().unwrap();
            let replaced = entries.iter().any(|(n, _)| n == name);
            entries.retain(|(n, _)| n != name);
            entries.push((name.to_string(), body.to_string()));
            let mut v: serde_json::Value = serde_json::from_str(PROVIDERS_SAVE_84).unwrap();
            v["name"] = (*name).into();
            v["replaced"] = replaced.into();
            v["bytes"] = body.len().into();
            return (
                Some(0),
                Ok(Output {
                    text: v.to_string(),
                    truncated: false,
                    stderr: String::new(),
                }),
            );
        }
        if a.starts_with(&["ask", "-"]) && !self.old_ask.load(Ordering::Relaxed) {
            self.calls.lock().unwrap().push(args.to_vec());
            let q = input.map(String::from_utf8_lossy).unwrap_or_default();
            let v612 = self.v612.lock().unwrap().is_some();
            return ask_answer(q.trim(), cancel, v612);
        }
        // 3.24.0: `http import <url> … --json` (Kludge 7.7.0). A link with
        // `secured` in it answers 401 (exit 3) unless a preset or the
        // pasted token (on stdin) comes with it.
        if let ["http", "import", url, rest @ ..] = a.as_slice()
            && url.starts_with("http")
            && rest.contains(&"--json")
        {
            self.calls.lock().unwrap().push(args.to_vec());
            let preset = rest.windows(2).any(|w| w == ["--preset", "QA"]);
            let token = rest.windows(2).any(|w| w == ["--token", "-"])
                && input.is_some_and(|i| i == PASTED_TOKEN.as_bytes());
            if url.contains("secured") && !preset && !token {
                return (Some(3), Err(Failure::Exit(LINK_401.to_string())));
            }
            return (
                Some(0),
                Ok(Output {
                    text: LINK_IMPORT.to_string(),
                    truncated: false,
                    stderr: String::new(),
                }),
            );
        }
        self.run(args, timeout, cancel)
    }

    fn run(
        &self,
        args: &[String],
        _timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> (Option<i32>, Result<Output, Failure>) {
        self.calls.lock().unwrap().push(args.to_vec());
        if let Some(closed) = self.store_closed(args) {
            return closed;
        }
        let ok = |t: &str| {
            (
                Some(0),
                Ok(Output {
                    text: t.to_string(),
                    truncated: false,
                    stderr: String::new(),
                }),
            )
        };
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        let usage = |code: i32, text: &str| (Some(code), Err(Failure::Exit(text.to_string())));
        // What Kludge says on stderr of a good call (`http import`).
        let said = |t: &str| {
            (
                Some(0),
                Ok(Output {
                    text: String::new(),
                    truncated: false,
                    stderr: t.to_string(),
                }),
            )
        };
        // A good call with a note on stderr.
        let noted = |t: &str, note: &str| {
            (
                Some(0),
                Ok(Output {
                    text: t.to_string(),
                    truncated: false,
                    stderr: note.to_string(),
                }),
            )
        };
        let ask = !self.old_ask.load(Ordering::Relaxed);
        let s3 = self.s3.load(Ordering::Relaxed);
        let wait_for_cancel = || {
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(2) {
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            false
        };
        let big = self.big.load(Ordering::Relaxed);
        match a.as_slice() {
            ["--version"] => {
                let hold = self.version_hold.lock().unwrap().take();
                if let Some(rx) = hold {
                    let _ = rx.recv();
                }
                ok(&self.version.lock().unwrap())
            }
            ["cloud", "s3", "ls", "fake-bucket/logs/", ..] if s3 && big > 0 => ok(&s3_big(big)),
            // 3.32.0: a prefix that does not end in `/` (a wildcard's
            // text), as Kludge passes it to S3 (`ListObjectsV2` with
            // `prefix` as given and `delimiter=/`): the keys of `logs/`
            // that start with it, case and all, named in full.
            ["cloud", "s3", "ls", at, "--all", "--json", ..]
                if s3 && at.starts_with("fake-bucket/logs/") && !at.ends_with('/') =>
            {
                let all = if big > 0 { s3_big(big) } else { s3_logs_all() };
                ok(&s3_starting(&all, &at["fake-bucket/".len()..]))
            }
            ["db", "rows", ..] if self.old => usage(1, OLD_DB_ROWS),
            ["db", "get", ..] if self.old => usage(1, OLD_DB_GET),
            ["db", "list"] => ok(DB_LIST),
            ["db", "rows", _, "--prefix", "slow", ..] => {
                if wait_for_cancel() {
                    (None, Err(Failure::Cancelled))
                } else {
                    ok(r#"{"table":"x","rows":[],"next":null}"#)
                }
            }
            ["db", "rows", t, "--prefix", p, ..] => ok(&db_prefix_page(t, p)),
            ["db", "rows", "http/history", ..] => ok(DB_ROWS_HISTORY),
            ["db", "rows", .., "--after", "local", "--json"] => ok(DB_ROWS_AFTER),
            ["db", "rows", .., "--after", "prod", "--json"] => ok(DB_ROWS_LAST),
            ["db", "rows", ..] => ok(DB_ROWS),
            [
                "db",
                "get",
                "env/profiles",
                "pluck-scratch",
                "--reveal",
                "--json",
            ] => ok(DB_GET_REVEAL),
            // Masked: exit 0, a line on stderr.
            ["db", "get", "env/profiles", "pluck-scratch", "--json"] => (
                Some(0),
                Ok(Output {
                    text: DB_GET.to_string(),
                    truncated: false,
                    stderr: DB_GET_STDERR.to_string(),
                }),
            ),
            ["db", "get", "http/history", "hex:00065f6bb26479e1", ..] => ok(DB_GET_HISTORY),
            [
                "db",
                "get",
                t,
                k @ ("dev" | "local" | "prod" | "qa" | "sandbox"),
                ..,
            ] => ok(&db_plain(t, k, "{\n  \"cookies\": []\n}")),
            // A value past the detail's cap (1.5 MiB).
            ["db", "get", t, k @ "big", ..] => ok(&db_plain(t, k, &"x".repeat(CAP + CAP / 2))),
            ["db", "get", ..] => usage(1, DB_NO_ROW),
            ["profile", "show" | "set" | "unset", ..] if self.old => usage(1, OLD_PROFILE),
            ["profile", "show", .., "--reveal", "--json"] => ok(PROFILE_SHOW_REVEAL),
            ["profile", "show", ..] => ok(PROFILE_SHOW),
            ["profile", "set", ..] => ok(PROFILE_SET),
            ["profile", "unset", ..] => ok(PROFILE_UNSET),
            ["http", "import", "--curl", "-"] => said(IMPORT_CURL),
            // Kludge prints its help on stderr; 6.3.1 has none for import.
            ["http", "import", "--help"] if self.old_import.load(Ordering::Relaxed) => {
                usage(1, OLD_IMPORT_HELP)
            }
            ["http", "import", "--help"] => ok(IMPORT_HELP),
            ["http", "import", p] if p.ends_with("random.json") => usage(1, IMPORT_BAD),
            ["http", "import", ..] => said(IMPORT),
            ["http", "run", ..] => ok(HTTP_RUN),
            ["http", "presets", ..] if self.old => usage(1, OLD_PRESETS),
            ["cloud", "login", ..] if self.old => usage(1, OLD_LOGIN),
            ["http", "token", "--preset", ..] if self.old => usage(2, OLD_TOKEN),
            ["http", "presets", ..] if self.v77.load(Ordering::Relaxed) => {
                noted(PRESETS_77, PRESETS_77_STDERR)
            }
            ["http", "presets", ..] => ok(PRESETS),
            ["http", "token", "--preset", ..] => ok(TOKEN_PRESET),
            ["http", "send", ..]
                if a.contains(&"--edit") && self.refuse_edit.load(Ordering::Relaxed) =>
            {
                usage(2, "kludge: http send --edit: unknown field `bogus`\n")
            }
            // 3.18.0: `--json`, the status line on stderr; `--provider`
            // says where the body came from first (3.31.0: `--edit -` may
            // follow it).
            ["http", "send", ..] if a.contains(&"--provider") => {
                let name = a
                    .iter()
                    .position(|x| *x == "--provider")
                    .and_then(|i| a.get(i + 1))
                    .copied()
                    .unwrap_or("");
                noted(
                    SEND_JSON,
                    &format!("provider {name}: body from the schema\nHTTP 200 OK  12 ms  120 B\n"),
                )
            }
            ["http", "send", path, ..] if a.contains(&"--json") => noted(
                if path.contains("text") {
                    SEND_TEXT_JSON
                } else {
                    SEND_JSON
                },
                "HTTP 200 OK  12 ms  120 B\n",
            ),
            ["http", "send", ..] => ok(SEND_I),
            ["http", "providers", "show", name, ..] if self.no_cloud.load(Ordering::Relaxed) => {
                usage(
                    1,
                    &format!("http providers: provider {name} (needs the Cloud addon)\n"),
                )
            }
            // 3.31.0: a saved entry's body when there is one.
            ["http", "providers", "show", name, ..] => {
                let mut v: serde_json::Value = serde_json::from_str(PROVIDERS_SHOW).unwrap();
                v["name"] = (*name).into();
                if let Some((_, body)) = self
                    .provider_entries
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|(n, _)| n == name)
                {
                    v["source"] = "saved".into();
                    v["body"] = body.clone().into();
                }
                ok(&serde_json::to_string_pretty(&v).unwrap())
            }
            ["http", "providers", ..] if self.no_cloud.load(Ordering::Relaxed) => {
                usage(1, PROVIDERS_NO_CLOUD)
            }
            // 3.31.0: a provider saved here is marked saved.
            ["http", "providers", ..] => {
                let mut v: serde_json::Value = serde_json::from_str(PROVIDERS).unwrap();
                let saved = self.provider_entries.lock().unwrap();
                for row in v.as_array_mut().unwrap() {
                    if saved.iter().any(|(n, _)| row["name"] == n.as_str()) {
                        row["saved"] = true.into();
                    }
                }
                ok(&v.to_string())
            }
            ["http", "history", "-n", ..] => ok(HISTORY_LIST),
            // 3.26.0 (Kludge 8.1.0): flows and export.
            ["http", "entries", "delete", _, name, "--json"] => {
                let mut v: serde_json::Value = serde_json::from_str(ENTRIES_DELETE_81).unwrap();
                v["entry"] = (*name).into();
                ok(&v.to_string())
            }
            // 3.37.0 (Kludge 8.9.0): the Flows section.
            ["http", "flows", "delete", _, name, "--json"] => {
                let mut v: serde_json::Value = serde_json::from_str(FLOW_DELETE_89).unwrap();
                v["flow"] = (*name).into();
                ok(&v.to_string())
            }
            ["http", "flows", "targets", "flows", _, "--json"] => ok(FLOW_TARGETS_89),
            ["http", "flows", "--json"] => ok(FLOWS_89),
            ["http", "entries", "flows", "--json"] => ok(ENTRIES_81),
            ["http", "entries", p, "--json"] if p.starts_with("flows/") => ok(ENTRIES_81),
            ["http", "entries", _, "--json"] => ok("[]"),
            ["http", "export", c, "--format", format, "--out", out, ..] => {
                if self.export_taken.lock().unwrap().iter().any(|t| t == out) {
                    return usage(
                        1,
                        &EXPORT_EXISTS_81
                            .replace("/Users/me/Downloads/flows.postman_collection.json", out),
                    );
                }
                let answer = if *format == "hurl" {
                    EXPORT_HURL_82
                } else {
                    EXPORT_81
                };
                let mut v: serde_json::Value = serde_json::from_str(answer).unwrap();
                v["collection"] = (*c).into();
                v["format"] = (*format).into();
                v["path"] = (*out).into();
                ok(&v.to_string())
            }
            ["http", "show", _, "--entry", _, "--json", ..] => ok(SHOW_ENTRY_81),
            ["http", "show", _, "--json", ..] if self.v77.load(Ordering::Relaxed) => ok(SHOW_77),
            ["http", "show", _, "--json", ..] => ok(SHOW_JSON),
            ["cloud", "login", ..] => ok(LOGIN),
            ["cloud", "logout", ..] => ok(""),
            ["kg", "roots", ..] if self.unindexed.load(Ordering::Relaxed) => {
                ok(r#"[{"indexed": false, "root": "/tmp/fake-repo"}]"#)
            }
            ["kg", "roots", ..] => ok(*self.roots.lock().unwrap()),
            ["kg", "index", "--all"] => {
                if wait_for_cancel() {
                    (None, Err(Failure::Cancelled))
                } else {
                    ok("indexed\n")
                }
            }
            ["profile", "list", ..] => ok(PROFILES),
            ["http", "ls", ..] => ok(&self.http_ls()),
            ["notes", "ls", ..] => ok(NOTES_LS),
            ["kg", "search", "slow", ..] => {
                if wait_for_cancel() {
                    (None, Err(Failure::Cancelled))
                } else {
                    ok("[]")
                }
            }
            // The query word picks the trouble: `down` (no embedder: 6.8.0
            // falls back to the text hits, `down66` is 6.6.0's failure),
            // `nomodel` (the same fallback), `mismatch` (768 vs 2048, no
            // server), `upgrading` (the index re-embedding), `zzzz`
            // (nothing).
            // `fallback611`: 6.11.0's fallback rows (`"vectors": false`).
            ["kg", "search", "fallback611", ..] => noted(KG_FALLBACK_611, RELATED_FALLBACK_611),
            ["notes", "search", "fallback611", "--related", ..] => {
                noted(RELATED_FALLBACK_611_JSON, RELATED_FALLBACK_611)
            }
            ["kg", "search", "down", ..] => noted(KG_SEARCH, VECTORS_UNAVAILABLE),
            ["kg", "search", "down66", ..] => usage(1, KG_SEARCH_DOWN),
            ["kg", "search", "nomodel", ..] => noted(KG_SEARCH, VECTORS_NO_MODEL),
            ["kg", "search", "mismatch", ..] => usage(1, KG_SEARCH_DIMS),
            ["kg", "search", "upgrading", ..] => noted(KG_SEARCH, KG_SEARCH_UPGRADING),
            ["kg", "search", "zzzz", ..] => ok("[]"),
            ["kg", "search", "contained", ..] => ok(KG_CONTAINED),
            ["kg", "search", ..] => ok(KG_SEARCH),
            ["kg", "symbol", "zzzz", ..] => ok("[]"),
            ["kg", "symbol", ..] => ok(KG_SYMBOL),
            ["notes", "search", q, "--related", ..] => match *q {
                "hold on" => {
                    if wait_for_cancel() {
                        (None, Err(Failure::Cancelled))
                    } else {
                        ok("[]")
                    }
                }
                // 6.8.0's related search does not fall back: it fails.
                "down" => usage(1, RELATED_DOWN),
                "mismatch" => usage(1, EMBED_DIMS),
                "nomodel" => usage(1, EMBED_NO_MODEL),
                // Should it fall back one day, as `kg search` does.
                "fallback" => noted(NOTES_SEARCH, VECTORS_UNAVAILABLE),
                "zzzz" => ok("[]"),
                _ => ok(NOTES_RELATED),
            },
            ["notes", "search", "zzzz", ..] => noted("[]", NOTHING_MATCHES),
            ["notes", "search", q @ ("down" | "mismatch" | "nomodel"), ..] => {
                noted("[]", &format!("notes search: nothing matches `{q}`\n"))
            }
            ["notes", "search", ..] => ok(NOTES_SEARCH),
            // A code hit's lines (3.20.0).
            ["kg", "show", _, "--json"] => ok(KG_SHOW_JSON),
            ["kg", "neighbourhood", "nothing", ..] => {
                noted(NEIGHBOURHOOD_EMPTY, NEIGHBOURHOOD_EMPTY_STDERR)
            }
            [
                "kg",
                verb @ ("show" | "why" | "neighbourhood" | "links"),
                arg,
                ..,
            ] => noted(
                &format!("fake kg {verb} of {arg}\n"),
                "python/main.py:20-28\n",
            ),
            ["ask", ..] if !ask => usage(1, OLD_ASK),
            ["ask", "--dry-run", ..] if self.v612.lock().unwrap().is_some() => {
                let (out, err) = self.v612.lock().unwrap().unwrap();
                (
                    Some(if err.is_empty() { 0 } else { 1 }),
                    Ok(Output {
                        text: out.to_string(),
                        truncated: false,
                        stderr: err.to_string(),
                    }),
                )
            }
            ["ask", "--help"] => ok(ASK_HELP),
            // A question on the command line, not on stdin.
            ["ask", ..] => usage(2, ASK_USAGE),
            ["config", "export", "config"] => ok(CONFIG_SEARCH),
            ["embeddings", ..] => {
                let json = a.contains(&"--json");
                // Exit 1 with the answer on stdout (`stream` hands both).
                let one = |t: &str| {
                    (
                        Some(1),
                        Ok(Output {
                            text: t.to_string(),
                            truncated: false,
                            stderr: String::new(),
                        }),
                    )
                };
                match *self.check.lock().unwrap() {
                    CheckMode::None => usage(1, OLD_EMBEDDINGS),
                    CheckMode::Text if json => usage(2, OLD_CHECK_JSON),
                    CheckMode::Text => one(CHECK_MISMATCH_TEXT),
                    CheckMode::Ok if json => ok(CHECK_JSON),
                    CheckMode::Ok => ok(EMBEDDINGS_CHECK),
                    CheckMode::Mismatch => one(CHECK_MISMATCH),
                    CheckMode::Failed => one(CHECK_FAILED),
                    CheckMode::Assumed => one(CHECK_ASSUMED),
                    CheckMode::Reembedding => ok(CHECK_611_REEMBEDDING),
                }
            }
            // 6.8.0 ignores `--json` (its text); 6.11.0's JSON exits 1
            // with no server.
            ["server", "status", ..] => {
                let st = *self.status.lock().unwrap();
                if st.contains("\"server\": null") {
                    (
                        Some(1),
                        Ok(Output {
                            text: st.to_string(),
                            truncated: false,
                            stderr: String::new(),
                        }),
                    )
                } else {
                    ok(st)
                }
            }
            ["http", "history", "show", _, "--reveal"] => ok(HISTORY_612_REVEAL),
            // 6.12.0 masks it and says so on stderr; an older Kludge
            // prints it as it came.
            ["http", "history", "show", _] if self.v612.lock().unwrap().is_some() => {
                noted(HISTORY_612, HISTORY_612_STDERR)
            }
            ["http", "history", "show", _] => ok(HISTORY_612_REVEAL),
            // 3.30.0: a flow's request as sent (text, as Kludge 8.1.0's).
            ["http", "show", path, "--entry", name, "--reveal", ..] => {
                ok(&format!("GET {path} with {name}'s secrets"))
            }
            ["http", "show", path, "--entry", name, ..] => {
                ok(&format!("GET {path} with {name}: X-Api-Key: ********"))
            }
            ["http", "show", path, "--reveal", ..] => ok(&format!("GET {path} with secrets")),
            ["http", "show", path, ..] => ok(&format!("GET {path}")),
            // Kludge prints its help on stderr.
            [_, "--help"] => (
                Some(0),
                Ok(Output {
                    text: String::new(),
                    truncated: false,
                    stderr: format!("kludge {} - help", a[0]),
                }),
            ),
            ["cloud", "s3", "get", "fake-bucket/config/app.json", ..] => ok(S3_GET_JSON),
            // 3.31.1: a bucket to browse (`s3`).
            ["cloud", "s3", "ls", "--json", ..] if s3 => ok(S3_BUCKETS),
            ["cloud", "s3", "ls", "fake-bucket", "--json", ..] if s3 => ok(S3_TOP),
            ["cloud", "s3", "ls", "fake-bucket/logs/", "--json", ..] if s3 => {
                noted(S3_LOGS_PAGE1, S3_ONE_PAGE)
            }
            [
                "cloud",
                "s3",
                "ls",
                "fake-bucket/logs/",
                "--all",
                "--json",
                ..,
            ] if s3 => ok(&s3_logs_all()),
            ["cloud", "s3", "ls", "fake-bucket/logs/2026/", ..] if s3 => ok(S3_LOGS_2026),
            ["cloud", "valkey", "get", "session:7", ..] => ok(VALKEY_JSON),
            ["cloud", "valkey", "get", "prefs:7", ..] => ok(VALKEY_STRING),
            ["cloud", "valkey", "get", "motd", ..] => ok("hello {not json}\n"),
            ["cloud", ..] => (Some(1), Err(Failure::Exit(NO_CREDS.to_string()))),
            _ => ok(""),
        }
    }
}

/// `kludge ask - --json` with `q` on stdin, as 6.10.0 answers: `no
/// agent` fails (exit 1, the `error` event and `ask: …` on stderr),
/// `nothing` and `fallback` carry Kludge's stderr notes, `hold on` waits to
/// be stopped (2 s), anything else is the answer (`v612`: 6.12.0's, its
/// code sources with their root).
pub(crate) fn ask_answer(
    q: &str,
    cancel: Option<&AtomicBool>,
    v612: bool,
) -> (Option<i32>, Result<Output, Failure>) {
    let out = |code: i32, text: &str, stderr: &str| {
        (
            Some(code),
            Ok(Output {
                text: text.to_string(),
                truncated: false,
                stderr: stderr.to_string(),
            }),
        )
    };
    match q {
        "" => (Some(2), Err(Failure::Exit(ASK_USAGE.to_string()))),
        "no agent" => out(1, ASK_NO_AGENT, ASK_NO_AGENT_STDERR),
        "nothing" => out(0, ASK_NOTHING, ASK_NOTHING_STDERR),
        "fallback" => out(0, ASK_JSONL, ASK_FALLBACK_STDERR),
        "hold on" => {
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(2) {
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return (None, Err(Failure::Cancelled));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            out(0, ASK_JSONL, "")
        }
        _ if v612 => out(0, ASK_612, ""),
        _ => out(0, ASK_JSONL, ""),
    }
}

pub fn fake() -> (KludgeSource, Arc<Fake>) {
    fake_kludge(false)
}

pub fn fake_kludge(old: bool) -> (KludgeSource, Arc<Fake>) {
    let f = fake_runner(old);
    let mut k = KludgeSource::with_runner(f.clone(), PathBuf::from("/x/kludge"));
    k.debounce_scale = 0.1;
    (k, f)
}

/// HTTP's tree (3.18.0) on the fake Kludge.
pub fn fake_http() -> (KludgeSource, Arc<Fake>) {
    fake_http_kludge(false)
}

pub fn fake_http_kludge(old: bool) -> (KludgeSource, Arc<Fake>) {
    let f = fake_runner(old);
    let mut k = crate::sources::http::with_runner(f.clone(), PathBuf::from("/x/kludge"));
    k.debounce_scale = 0.1;
    (k, f)
}

/// The fake Kludge (`old`: 5.17.0's verbs).
pub fn fake_runner(old: bool) -> Arc<Fake> {
    Arc::new(Fake {
        calls: Mutex::new(Vec::new()),
        inputs: Mutex::new(Vec::new()),
        old,
        old_import: AtomicBool::new(false),
        imported: Mutex::new(Vec::new()),
        old_ask: AtomicBool::new(false),
        roots: Mutex::new(KG_ROOTS),
        unindexed: AtomicBool::new(false),
        check: Mutex::new(CheckMode::None),
        status: Mutex::new(STATUS_NOT_RUNNING),
        v612: Mutex::new(None),
        closed: Mutex::new(None),
        no_cloud: AtomicBool::new(false),
        refuse_edit: AtomicBool::new(false),
        version: Mutex::new(""),
        v77: AtomicBool::new(false),
        export_taken: Mutex::new(Vec::new()),
        provider_entries: Mutex::new(Vec::new()),
        refuse_save: AtomicBool::new(false),
        s3: AtomicBool::new(false),
        big: std::sync::atomic::AtomicUsize::new(0),
        version_hold: Mutex::new(None),
    })
}

pub fn waker() -> Waker {
    Arc::new(|| {})
}

/// Visit `path` until `done` holds (2 s at most).
pub fn settle(k: &mut KludgeSource, path: &[usize], q: &str, done: impl Fn(&KludgeSource) -> bool) {
    let w = waker();
    let t = Instant::now();
    loop {
        k.visit(path, q, &w);
        if done(k) || t.elapsed() > Duration::from_secs(2) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub(crate) fn texts(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .map(|r| match r {
            Row::Node {
                text, hint, dim, ..
            } => {
                if *dim {
                    format!("({hint})")
                } else {
                    text.clone()
                }
            }
            _ => panic!("kludge rows are nodes"),
        })
        .collect()
}

pub(crate) fn loading(k: &KludgeSource, path: &[usize]) -> bool {
    texts(&k.rows_at(path, 0, "")) == ["(loading…)"]
}

#[test]
fn the_top_level_is_the_main_menus_entries_and_cloud_holds_the_account() {
    let (mut k, _) = fake();
    settle(&mut k, &[], "", |k| k.active.is_some());
    // 3.22.0: no longer a screen; no HTTP moved row.
    assert_eq!(
        texts(&k.rows_at(&[], 0, "")),
        [
            "Search code",
            "Ask",
            "Knowledge notes",
            "Open editor",
            "Cloud",
            "Databases",
            "Check tools",
            "Help"
        ]
    );
    assert_eq!(k.crumbs(&[]), ["Code (local)"]);
    assert_eq!(k.rows_at(&[], 0, "").len(), TOP_ROWS);
}

#[test]
fn each_start_node_opens_where_the_main_menu_says() {
    use crate::sources::root::Start;
    let (mut k, _) = fake();
    let top = |k: &KludgeSource| texts(&k.rows_at(&[], 0, ""));
    // Data & cloud › Cloud: the services, then the account.
    assert!(k.enter_at(Start::Cloud));
    settle(&mut k, &[], "", |k| k.active.is_some());
    assert_eq!(
        top(&k),
        ["S3", "DynamoDB", "Valkey", "Vault", "Account", "Help"]
    );
    assert_eq!(k.crumbs(&[]), ["Cloud (local)"]);
    let account = texts(&k.rows_at(&[4], 0, ""));
    assert_eq!(account.len(), 3);
    assert!(account[0].starts_with("Profile"), "{account:?}");
    assert_eq!(account[1..], ["Login", "Logout"]);
    assert_eq!(k.crumbs(&[4]), ["Cloud (local)", "Account"]);
    // Code › Search code: the kg verbs.
    assert!(k.enter_at(Start::KgTop));
    assert_eq!(top(&k)[..2], ["Search", "Symbol"]);
    assert_eq!(top(&k).last().map(String::as_str), Some("Help"));
    assert_eq!(k.crumbs(&[]), ["Search code"]);
    assert_eq!(k.crumbs(&[0]), ["Search code", "Search"]);
    // Code › Knowledge notes.
    assert!(k.enter_at(Start::KludgeNotes));
    settle(&mut k, &[], "", |k| !loading(k, &[]));
    assert_eq!(top(&k)[0], "Search text…");
    assert_eq!(k.crumbs(&[]), ["Knowledge notes"]);
    // Data & cloud › Databases: `db list`.
    assert!(k.enter_at(Start::Db));
    settle(&mut k, &[], "", |k| !loading(k, &[]));
    assert!(!top(&k).is_empty());
    assert_eq!(k.crumbs(&[]), ["Databases"]);
    // Code › Ask: the question level itself.
    assert!(k.enter_at(Start::Ask));
    assert_eq!(k.crumbs(&[]), ["Ask"]);
    assert!(k.start_detail().is_none());
    // Code › Open editor: the Ply sessions.
    assert!(k.enter_at(Start::OpenEditor));
    assert_eq!(k.crumbs(&[]), ["Open editor"]);
    // System › Check tools: a view, shown at once.
    assert!(k.enter_at(Start::Check));
    let id = k.start_detail().expect("Check tools is a view");
    assert_eq!(
        k.activate(&k.row(id as usize, None, String::new())),
        Action::Detail(id)
    );
    assert_eq!(k.start(), Some(Start::Check));
    // No row anywhere says HTTP moved (3.18.0's, for one release).
    k.start_at(Start::Cloud);
    for path in [vec![], vec![4], vec![5]] {
        assert!(
            texts(&k.rows_at(&path, 0, ""))
                .iter()
                .all(|t| !t.contains("moved")),
        );
    }
    // HTTP's tree has no such places.
    let (mut h, _) = fake_http();
    assert!(!h.enter_at(Start::Cloud));
}

#[test]
fn a_failed_level_shows_its_first_line_and_the_whole_error_on_enter() {
    let (mut k, _) = fake();
    // Cloud › S3
    settle(&mut k, &[4, 0], "", |k| !loading(k, &[4, 0]));
    let rows = k.rows_at(&[4, 0], 0, "");
    assert_eq!(rows.len(), 1);
    let Row::Node { hint, dim, id, .. } = &rows[0] else {
        unreachable!()
    };
    assert!(*dim);
    assert!(hint.starts_with("cloud s3 ls: profile local has no AWS credentials"));
    let Action::Detail(eid) = k.activate(&rows[0]) else {
        panic!("Enter on an error row shows it")
    };
    assert_eq!(eid, *id);
    let d = k.detail(eid).unwrap();
    assert_eq!(d.title, "S3 failed");
    assert!(matches!(d.body, Body::Failed(e) if e.contains("AWS_ACCESS_KEY_ID")));
}

#[test]
fn notes_have_the_search_rows_then_categories_then_notes() {
    let (mut k, _) = fake();
    settle(&mut k, &[2], "", |k| !loading(k, &[2]));
    assert_eq!(
        texts(&k.rows_at(&[2], 0, "")),
        [
            "Search text…",
            "Related (vector)…",
            "repos",
            "work",
            "Added: pinned, old",
            "Test",
            "# Rust — codelldb",
            "Help"
        ]
    );
    // Root search sees HTTP requests and note titles once loaded.
    let hits = texts(&k.rows(0, "codelldb"));
    assert_eq!(hits, ["Ask", "# Rust — codelldb"], "the Ask row first");
}

#[test]
fn a_query_level_debounces_and_drops_the_call_it_replaces() {
    let (mut k, f) = fake();
    let search = [0, 0]; // Code index › Search
    let w = waker();
    assert_eq!(texts(&k.rows_at(&search, 0, "")), ["(type to search code)"]);
    k.visit(&search, "slow", &w);
    let searches = |f: &Fake| {
        f.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.len() >= 2 && c[..2] == ["kg", "search"])
            .count()
    };
    assert_eq!(searches(&f), 0, "nothing runs inside the debounce");
    std::thread::sleep(KG_DEBOUNCE.mul_f32(0.1) + Duration::from_millis(20));
    k.visit(&search, "slow", &w);
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(searches(&f), 1);
    assert_eq!(texts(&k.rows_at(&search, 0, "slow")), ["(searching…)"]);
    // A new query: after its debounce the slow call is cancelled and the
    // new one answers.
    settle(&mut k, &search, "main", |k| {
        texts(&k.rows_at(&search, 0, "main")) == ["main", "main.py"]
    });
    assert_eq!(texts(&k.rows_at(&search, 0, "main")), ["main", "main.py"]);
    let slow = k.queries.get(&k.resolve(&search).unwrap()).unwrap();
    assert_eq!(slow.ran.as_deref(), Some("main"));
    assert_eq!(searches(&f), 2);
    // Enter on a hit shows `kg show`; Ctrl+Enter picks a Ply session to
    // open Kludge at the line in.
    let rows = k.rows_at(&search, 0, "main");
    let Action::Detail(id) = k.activate(&rows[0]) else {
        panic!()
    };
    assert_eq!(
        k.ctrl_enter(id),
        Some(Op::Pick {
            argv: vec![
                "/x/kludge".into(),
                "/Users/vgupta/source/python/main.py:20".into()
            ],
            root: Some("/Users/vgupta/source/python".into())
        })
    );
}

#[test]
fn run_verbs_wait_for_enter_and_profiles_reset_what_was_loaded() {
    let (mut k, f) = fake();
    let show = [0, 2];
    let w = waker();
    k.visit(&show, "python:main.py#main", &w);
    let rows = k.rows_at(&show, 0, "python:main.py#main");
    assert_eq!(texts(&rows), ["kludge kg show python:main.py#main"]);
    let Action::Detail(id) = k.activate(&rows[0]) else {
        panic!()
    };
    assert_eq!(k.node_text(id), "kludge kg show python:main.py#main");
    assert!(
        !f.calls
            .lock()
            .unwrap()
            .iter()
            .any(|c| c.len() >= 2 && c[..2] == ["kg", "show"]),
        "nothing runs until Enter"
    );
    // Picking a profile passes --profile and reloads Cloud's S3.
    settle(&mut k, &[4, 0], "", |k| !loading(k, &[4, 0]));
    k.set_profile("dev");
    assert_eq!(k.crumbs(&[]), ["Code (dev)"]);
    k.visit(&[4, 0], "", &w);
    assert!(loading(&k, &[4, 0]));
    settle(&mut k, &[4, 0], "", |k| !loading(k, &[4, 0]));
    let last_ls = f
        .calls
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|c| c.len() >= 3 && c[..3] == ["cloud", "s3", "ls"])
        .cloned()
        .unwrap();
    assert_eq!(last_ls, ["cloud", "s3", "ls", "--json", "--profile", "dev"]);
    // Profile rows: Kludge's active first, then each profile.
    settle(&mut k, &[4, 4, 0], "", |k| !loading(k, &[4, 4, 0]));
    let p = k.rows_at(&[4, 4, 0], 0, "");
    assert_eq!(texts(&p)[..3], ["Active profile (local)", "local", "dev"]);
    assert_eq!(
        k.activate(&p[2]),
        Action::Kludge(Op::SetProfile("dev".into()))
    );
}

#[test]
fn help_rows_show_what_kludge_prints_on_stderr() {
    let (mut k, _) = fake();
    // Code index › Help (the last row).
    let rows = k.rows_at(&[0], 0, "");
    let Action::Detail(id) = k.activate(rows.last().unwrap()) else {
        panic!("Help opens a detail")
    };
    k.open_detail(id, &waker());
    let t = Instant::now();
    while k.detail(id).unwrap().body == Body::Loading && t.elapsed() < Duration::from_secs(2) {
        k.visit(&[0], "", &waker());
        std::thread::sleep(Duration::from_millis(5));
    }
    // 3.20.0: Pluck's keys for the code index first, spelled out.
    assert_eq!(
        k.detail(id).unwrap().body,
        Body::Text {
            text: format!("{KG_HELP}\nkludge kg - help"),
            truncated: false
        }
    );
    for key in [
        "Ctrl+Shift+e",
        "Alt+Down",
        "Ctrl+p",
        "Ctrl+y",
        "Shift with them",
    ] {
        assert!(KG_HELP.contains(key), "{key}");
    }
    // 3.31.1: Cloud's Help (its last row) starts with the S3 wildcard.
    let rows = k.rows_at(&[4], 0, "");
    let Action::Detail(id) = k.activate(rows.last().unwrap()) else {
        panic!("Help opens a detail")
    };
    k.open_detail(id, &waker());
    let d = loaded(&mut k, id);
    assert_eq!(
        d.body,
        Body::Text {
            text: format!("{CLOUD_HELP}\nkludge cloud - help"),
            truncated: false
        }
    );
    assert!(CLOUD_HELP.contains("* and ?") && CLOUD_HELP.contains("Ctrl+r"));
    assert!(KG_HELP.contains("kept on screen"));
    // The profile row has no count.
    settle(&mut k, &[], "", |k| k.active.is_some());
    assert!(matches!(&k.rows_at(&[], 0, "")[0], Row::Node { tag, .. } if tag.is_empty()));
}

#[test]
fn binary_lookup_order_and_absence() {
    let home = Path::new("/Users/me");
    let only = |want: &'static str| move |p: &Path| p == Path::new(want);
    assert_eq!(
        find_binary(None, Some(home), only("/Users/me/.local/bin/kludge")),
        Some(PathBuf::from("/Users/me/.local/bin/kludge"))
    );
    assert_eq!(find_binary(None, Some(home), |_| false), None);
}

/// The run view of `id` once its run is over (2 s at most).
pub(crate) fn finished(k: &mut KludgeSource, id: u64) -> Detail {
    let t = Instant::now();
    loop {
        k.receive();
        let d = k.detail(id).expect("a run view");
        let done = matches!(
            &d.body,
            Body::Rich {
                run: Some(RunState::Done(_)),
                ..
            }
        );
        if done || t.elapsed() > Duration::from_secs(2) {
            // Its end message, too.
            std::thread::sleep(Duration::from_millis(20));
            k.receive();
            return k.detail(id).unwrap();
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub(crate) fn spans(d: &Detail) -> &[Span] {
    match &d.body {
        Body::Rich { spans, .. } => spans,
        other => panic!("a rich body, not {other:?}"),
    }
}

pub(crate) fn shown(d: &Detail) -> String {
    spans(d)
        .iter()
        .map(|s| {
            if s.secret {
                super::super::mask(&s.text)
            } else {
                s.text.clone()
            }
        })
        .collect()
}

pub(crate) fn calls(f: &Fake) -> Vec<Vec<String>> {
    f.calls.lock().unwrap().clone()
}

#[test]
fn an_older_kludge_says_so_and_login_never_falls_back_to_cloud_check() {
    let (mut k, f) = fake_kludge(true);
    // HTTP's token presets (its own tree since 3.18.0).
    let (mut h, _) = fake_http_kludge(true);
    settle(&mut h, &[2], "", |k| !loading(k, &[2]));
    let rows = h.rows_at(&[2], 0, "");
    assert_eq!(texts(&rows), ["(needs a newer Kludge (update Kludge))"]);
    assert_eq!(
        h.activate(&rows[0]),
        Action::Nothing,
        "it does nothing else"
    );
    // Cloud › Account › Login
    let rows = &k.rows_at(&[4, 4], 0, "")[1..];
    let Action::Kludge(Op::Run(n)) = k.activate(&rows[0]) else {
        panic!("Enter logs in")
    };
    let id = k.start_run(n, &waker()).unwrap();
    let d = finished(&mut k, id);
    assert_eq!(shown(&d), "needs a newer Kludge (update Kludge)\n");
    assert!(
        matches!(&d.body, Body::Rich { run: Some(RunState::Done(e)), .. } if e.starts_with("exit 1"))
    );
    assert!(!calls(&f).iter().any(|c| c.contains(&"check".to_string())));
    assert_eq!(k.take_status().as_deref(), Some(NEEDS_NEWER));
}

#[test]
fn login_stores_credentials_shows_who_and_reloads_cloud() {
    let (mut k, f) = fake();
    settle(&mut k, &[], "", |k| k.active.is_some());
    // S3 loaded (its credentials error), then a login.
    settle(&mut k, &[4, 0], "", |k| !loading(k, &[4, 0]));
    let rows = &k.rows_at(&[4, 4], 0, "")[1..];
    assert!(matches!(&rows[0], Row::Node { hint, .. } if hint.contains("no AWS calls")));
    let Action::Kludge(Op::Run(n)) = k.activate(&rows[0]) else {
        panic!()
    };
    let id = k.start_run(n, &waker()).unwrap();
    let d = finished(&mut k, id);
    assert!(
        shown(&d).starts_with("logged in: dev · stored · "),
        "{}",
        shown(&d)
    );
    assert!(!shown(&d).contains('{'), "the JSON is not shown as is");
    let login: Vec<Vec<String>> = calls(&f)
        .into_iter()
        .filter(|c| c[0] == "cloud" && c[1] != "s3")
        .collect();
    assert_eq!(login, [["cloud", "login", "local", "--json"]]);
    assert!(loading(&k, &[4, 0]), "Cloud reloads after a login");
}

#[test]
fn a_running_index_is_stopped_with_its_key_and_reports_it() {
    let (mut k, _) = fake();
    settle(&mut k, &[0, 9], "", |k| !loading(k, &[0, 9]));
    let rows = k.rows_at(&[0, 9], 0, "");
    assert_eq!(texts(&rows)[0], "Index all roots");
    let Action::Detail(n) = k.activate(&rows[0]) else {
        panic!("Enter explains, with no run yet")
    };
    let Some(Op::Run(n)) = k.ctrl_enter(n) else {
        panic!()
    };
    let id = k.start_run(n, &waker()).unwrap();
    assert!(k.running(id));
    assert_eq!(k.detail_keys(id), ["Ctrl+k stop"]);
    // A second Ctrl+Enter while it runs only shows it.
    assert_eq!(k.start_run(n, &waker()), Some(id));
    assert!(k.stop(id));
    let d = finished(&mut k, id);
    assert!(
        matches!(&d.body, Body::Rich { run: Some(RunState::Done(e)), .. } if e.starts_with("stopped · ")),
        "{:?}",
        d.body
    );
    assert!(!k.running(id));
    assert_eq!(k.detail_keys(id), ["Ctrl+Enter run again"]);
    // Enter on the row now shows the last run.
    let rows = k.rows_at(&[0, 9], 0, "");
    assert_eq!(k.activate(&rows[0]), Action::Kludge(Op::LastRun(n)));
}

#[test]
fn open_kludge_lists_ply_sessions_or_says_there_are_none() {
    let (mut k, _) = fake();
    // No ply: one dim row, nothing to open.
    settle(&mut k, &[3], "", |k| !loading(k, &[3]));
    let rows = k.rows_at(&[3], 0, "");
    assert_eq!(texts(&rows), [format!("({NO_SESSION})")]);
    assert_eq!(k.activate(&rows[0]), Action::Nothing);
    // Ply with sessions (Pluck's own left out); each is listed afresh when
    // the level is entered again.
    let ply = Arc::new(FakePly {
        ls: "* scratch\n  pluck-searxng\n  other\n".into(),
        calls: Mutex::new(Vec::new()),
    });
    k.ply = Some(ply.clone());
    k.visit(&[], "", &waker());
    settle(&mut k, &[3], "", |k| {
        texts(&k.rows_at(&[3], 0, "")).len() == 3
    });
    let rows = k.rows_at(&[3], 0, "");
    assert_eq!(
        texts(&rows),
        ["scratch", "other", &format!("({})", crate::ply::OLDER)]
    );
    assert!(matches!(&rows[0], Row::Node { hint, .. }
        if hint.contains("focused pane") && hint.ends_with("window open")));
    assert_eq!(
        k.activate(&rows[0]),
        Action::Kludge(Op::TypeInto {
            session: "scratch".into(),
            attached: true,
            argv: vec!["/x/kludge".into()]
        })
    );
    // A code hit's Ctrl+Enter: the same level, for its file and line.
    k.set_picker(vec!["/x/kludge".into(), "/src/a.py:3".into()], None);
    let pick = [3, 0, PICK];
    settle(&mut k, &pick, "", |k| {
        texts(&k.rows_at(&pick, 0, "")).len() == 3
    });
    let rows = k.rows_at(&pick, 0, "");
    assert!(
        matches!(k.activate(&rows[1]), Action::Kludge(Op::TypeInto { session, argv, .. })
        if session == "other" && argv[1] == "/src/a.py:3")
    );
    assert_eq!(
        k.crumbs(&pick).last().map(String::as_str),
        Some("Open in editor")
    );
    assert!(
        ply.calls
            .lock()
            .unwrap()
            .iter()
            .all(|c| c == &["ls"] || c == &["--version"]),
        "only asked and listed"
    );
}

/// 3.16.0, Ply 2.7.0: Open Kludge and a code hit ask where to open
/// Kludge (a new pane or tab, never typed), the place picked last for the
/// root highlighted while its window is open (3.17.4).
#[test]
fn with_ply_2_7_open_kludge_and_a_hit_ask_where_and_open_a_new_pane() {
    let (mut k, _) = fake();
    k.home = Some(PathBuf::from("/Users/me"));
    let ply = Arc::new(crate::ply::tests::FakePly::new(
        "ply 2.7.0\n",
        crate::ply::tests::LS,
    ));
    k.ply = Some(ply.clone());
    settle(&mut k, &[3], "", |k| !loading(k, &[3]));
    let rows = k.rows_at(&[3], 0, "");
    assert_eq!(
        texts(&rows),
        [
            "work · new pane here",
            "work · new tab",
            "demo · new pane here",
            "demo · new tab",
            "notes",
            "old",
            "New terminal session kludge in ~"
        ]
    );
    assert_eq!(k.keys(&rows[0]), ["Enter open it there"]);
    let Action::Kludge(Op::RunIn(n)) = k.activate(&rows[0]) else {
        panic!("{:?}", k.activate(&rows[0]))
    };
    assert!(k.run_in(n, &waker()));
    let t = Instant::now();
    while !ply.calls().iter().any(|c| c[0] == "run") && t.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let run = ply.calls().into_iter().find(|c| c[0] == "run").unwrap();
    assert_eq!(&run[..4], ["run", "work", "--split", "right"]);
    assert!(!run.contains(&"--keep".to_string()) && !run.contains(&"--new".to_string()));
    let cwd = run.iter().position(|a| a == "--cwd").unwrap();
    assert_eq!(run[cwd + 1], "/Users/me", "Open Kludge: from home");
    assert_eq!(run.last().map(String::as_str), Some("/x/kludge"));
    assert!(!ply.calls().iter().any(|c| c[0] == "send"), "never typed");
    assert_eq!(
        k.places.get("kludge:").map(String::as_str),
        Some("ply-pane:work")
    );
    // A code hit under /Users/me/src/demo: the windows open first (most
    // recently used), the root's session saying it is in the project.
    k.set_picker(
        vec!["/x/kludge".into(), "/Users/me/src/demo/a.py:3".into()],
        Some("/Users/me/src/demo".into()),
    );
    let pick = [3, 0, PICK];
    settle(&mut k, &pick, "", |k| !loading(k, &pick));
    let rows = k.rows_at(&pick, 0, "");
    assert_eq!(texts(&rows)[0], "work · new pane here");
    assert_eq!(texts(&rows)[2], "demo · new pane here");
    assert!(hint_of(&rows[2]).contains("in the project (tab 1, ~/src/demo)"));
    assert_eq!(
        texts(&rows).last().map(String::as_str),
        Some("New terminal session demo-2 in ~/src/demo")
    );
    assert!(
        texts(&rows).iter().all(|t| t != "Here in Pluck"),
        "no in-Pluck edit"
    );
    assert_eq!(k.take_preselect(&pick), Some(0));
    // A name typed: a new session of it, opened from the root.
    k.visit(&pick, "edit", &waker());
    let typed = k.rows_at(&pick, 0, "edit");
    let last = typed.last().unwrap();
    assert_eq!(hint_of(last), "the name typed · opens a new window");
    let Action::Kludge(Op::RunTyped { of, place }) = k.activate(last) else {
        panic!()
    };
    assert_eq!(place, crate::ply::Place::New("edit".into()));
    // `/Users/me/src/demo` is not on this machine: its tab opens from home.
    assert!(k.run_at(of, place, &waker()));
    let t = Instant::now();
    while ply.calls().iter().filter(|c| c[0] == "run").count() < 2
        && t.elapsed() < Duration::from_secs(2)
    {
        std::thread::sleep(Duration::from_millis(5));
    }
    let run = ply.calls().into_iter().rfind(|c| c[0] == "run").unwrap();
    assert_eq!(&run[..4], ["run", "edit", "--tab", "--new"]);
    let title = run.iter().position(|a| a == "--title").unwrap();
    assert_eq!(run[title + 1], "kludge · a.py:3");
    assert_eq!(
        run[run.len() - 2..],
        ["/x/kludge", "/Users/me/src/demo/a.py:3"]
    );
    assert_eq!(
        k.places
            .get("kludge:/Users/me/src/demo")
            .map(String::as_str),
        Some("ply:edit")
    );
    // Next time that session would be highlighted, but it is gone here
    // (no window of it open): the window open's new pane, not a new
    // session.
    k.set_picker(
        vec!["/x/kludge".into(), "/Users/me/src/demo/a.py:3".into()],
        Some("/Users/me/src/demo".into()),
    );
    settle(&mut k, &pick, "", |k| !loading(k, &pick));
    assert_eq!(k.take_preselect(&pick), Some(0));
}

/// 3.18.0, Ply 3.3.0: a hit's picker starts with a new pane beside each
/// of the root's panes, the first highlighted; Enter splits beside that
/// pane (`--at`, `--at-title` only for a pane Pluck named), the session
/// is remembered, and a pane Ply says is gone gets a new tab, said.
#[test]
fn with_ply_3_3_a_hit_opens_beside_the_roots_pane_or_says_where_it_went() {
    let (mut k, _) = fake();
    k.home = Some(PathBuf::from("/Users/me"));
    let ply = Arc::new(crate::ply::tests::FakePly::new(
        "ply 3.3.0\n",
        crate::ply::tests::LS,
    ));
    k.ply = Some(ply.clone());
    let hit = || {
        (
            vec!["/x/kludge".to_string(), "/Users/me/src/demo/a.py:3".into()],
            Some("/Users/me/src/demo".to_string()),
        )
    };
    let (argv, root) = hit();
    k.set_picker(argv, root);
    let pick = [3, 0, PICK];
    settle(&mut k, &pick, "", |k| !loading(k, &pick));
    let rows = k.rows_at(&pick, 0, "");
    assert_eq!(
        texts(&rows),
        [
            "new pane next to demo · tab 1 · ~/src/demo · idle",
            "new pane next to demo · tab 2 · ~/src/demo/api · bash",
            "new pane next to demo · tab 3 · ~/src/demo/sub · ply",
            "work · new pane here",
            "demo · new pane here",
            "work · new tab",
            "demo · new tab",
            "notes",
            "old",
            "New terminal session demo-2 in ~/src/demo",
        ]
    );
    assert_eq!(k.take_preselect(&pick), Some(0));
    let runs = || {
        ply.calls()
            .into_iter()
            .filter(|c| c[0] == "run")
            .collect::<Vec<_>>()
    };
    let opened = |k: &mut KludgeSource| {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(2) {
            if let Some(s) = k.take_status()
                && s.contains("open in Ply")
            {
                return s;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        "no status".to_string()
    };
    // Beside Issei's launch (a title Pluck gave): `--at-title`.
    let Action::Kludge(Op::RunIn(n)) = k.activate(&rows[1]) else {
        panic!("{:?}", k.activate(&rows[1]))
    };
    assert!(k.run_in(n, &waker()));
    assert_eq!(opened(&mut k), "kludge · a.py:3: open in Ply demo · tab 2");
    assert_eq!(
        runs()[0][..8],
        [
            "run",
            "demo",
            "--split",
            "right",
            "--at",
            "1",
            "--at-title",
            "demo · local · run"
        ]
    );
    assert_eq!(
        k.places
            .get("kludge:/Users/me/src/demo")
            .map(String::as_str),
        Some("ply-at:demo")
    );
    // Beside `quick` (not a title Pluck gives): no `--at-title`; Ply says
    // it is gone, so a new tab of the same session, and the footer says so.
    ply.at_errs
        .lock()
        .unwrap()
        .push("Error: run: no such pane: 2\n");
    let (argv, root) = hit();
    k.set_picker(argv, root);
    settle(&mut k, &pick, "", |k| !loading(k, &pick));
    assert_eq!(
        k.take_preselect(&pick),
        Some(0),
        "the session kept: its first pane"
    );
    let rows = k.rows_at(&pick, 0, "");
    let Action::Kludge(Op::RunIn(n)) = k.activate(&rows[2]) else {
        panic!()
    };
    assert!(k.run_in(n, &waker()));
    assert_eq!(
        opened(&mut k),
        "kludge · a.py:3: open in Ply demo · tab 2 (pane 2 is gone, so a new tab)"
    );
    let runs = runs();
    assert_eq!(runs.len(), 3);
    assert_eq!(
        runs[1][..6],
        ["run", "demo", "--split", "right", "--at", "2"]
    );
    assert!(!runs[1].contains(&"--at-title".to_string()));
    assert_eq!(runs[2][..3], ["run", "demo", "--tab"]);
}

impl Detail {
    pub(crate) fn body_state(&self) -> Option<&RunState> {
        match &self.body {
            Body::Rich { run, .. } => run.as_ref(),
            _ => None,
        }
    }
}

// ───────── 3.9.0: imports, collection runs, profile env ─────────

pub(crate) fn hint_of(r: &Row) -> String {
    match r {
        Row::Node { hint, .. } => hint.clone(),
        _ => unreachable!(),
    }
}

pub(crate) fn id_of(r: &Row) -> u64 {
    match r {
        Row::Node { id, .. } => *id,
        _ => unreachable!(),
    }
}

/// The first footer line the source has (2 s at most).
pub(crate) fn status_soon(k: &mut KludgeSource) -> Option<String> {
    let t = Instant::now();
    loop {
        if let Some(s) = k.take_status() {
            return Some(s);
        }
        if t.elapsed() > Duration::from_secs(2) {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub(crate) fn http_ls_count(f: &Fake) -> usize {
    calls(f)
        .iter()
        .filter(|c| c.len() >= 2 && c[..2] == ["http", "ls"])
        .count()
}

// ───────── 3.11.0: the Import curl form ─────────

pub(crate) const ORDER_CURL: &str = "curl -X POST https://api.example.test/v1/orders?page=2 \
    -H 'Authorization: Bearer fake-token-5678' -d '{\"item\":\"x\"}'";

/// Open the form (as the panel does) and let it settle: what `http
/// import` takes known, HTTP listed, the preview back.
pub(crate) fn open_form(k: &mut KludgeSource, curl: Option<&str>, collection: &str) {
    let w = waker();
    k.open_form(curl.map(str::to_string), collection, &w);
    let t = Instant::now();
    loop {
        k.drive_form(&w);
        let done = k.import_support() != Some(form::Support::Asking)
            && k.collections().is_some()
            && k.form()
                .is_some_and(|f| f.curl.trim().is_empty() || f.preview != form::Preview::Waiting);
        if done || t.elapsed() > Duration::from_secs(2) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The import's answer (2 s at most).
pub(crate) fn imported_soon(k: &mut KludgeSource) -> Option<Imported> {
    let t = Instant::now();
    loop {
        if let Some(i) = k.take_imported() {
            return Some(i);
        }
        if k.form().is_some_and(|f| !f.importing()) || t.elapsed() > Duration::from_secs(2) {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Where `take_jump` lands once HTTP is listed again (2 s at most).
pub(crate) fn jump_soon(k: &mut KludgeSource) -> Option<(Vec<usize>, usize)> {
    let t = Instant::now();
    loop {
        let h = k.http_index().unwrap();
        k.visit(&[h], "", &waker());
        if let Some(j) = k.take_jump() {
            return Some(j);
        }
        if t.elapsed() > Duration::from_secs(2) {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub(crate) fn form_imports(f: &Fake) -> Vec<(Vec<String>, String)> {
    f.inputs
        .lock()
        .unwrap()
        .iter()
        .filter(|(a, _)| !a.contains(&"--dry-run".to_string()))
        .cloned()
        .collect()
}

/// A scratch home with a Downloads and a Desktop.
pub(crate) fn scratch_home(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("pluck-home-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("Downloads")).unwrap();
    std::fs::create_dir_all(d.join("Desktop/bruno-col")).unwrap();
    std::fs::write(
        d.join("Downloads/postman.json"),
        r#"{"info": {"schema": "https://schema.getpostman.com/json/collection/v2.1.0/"}}"#,
    )
    .unwrap();
    std::fs::write(d.join("Downloads/package.json"), r#"{"name": "x"}"#).unwrap();
    std::fs::write(d.join("Downloads/readme.txt"), "x").unwrap();
    std::fs::write(d.join("Desktop/bruno-col/bruno.json"), "{}").unwrap();
    d
}

/// The Profile level's `<name> env` row for `name`: its path.
pub(crate) fn env_level(k: &mut KludgeSource, name: &str) -> Vec<usize> {
    settle(k, &[], "", |k| k.active.is_some());
    settle(k, &[4, 4, 0], "", |k| !loading(k, &[4, 4, 0]));
    let want = format!("{name} env");
    let rows = k.rows_at(&[4, 4, 0], 0, "");
    let i = rows
        .iter()
        .position(|r| texts(std::slice::from_ref(r))[0] == want)
        .expect("an env row per profile");
    let path = vec![4, 4, 0, i];
    settle(k, &path, "", |k| !loading(k, &path));
    path
}

#[test]
fn profile_env_lists_masked_keys_and_reveals_until_left() {
    let (mut k, _) = fake();
    let p = env_level(&mut k, "local");
    let rows = k.rows_at(&p, 0, "");
    assert_eq!(texts(&rows), ["HTTP", "Env"]);
    assert!(matches!(&rows[0], Row::Node { tag, .. } if tag == "2"));
    let http = [p.clone(), vec![0]].concat();
    let keys = k.rows_at(&http, 0, "");
    assert_eq!(texts(&keys), ["baseUrl", "API_TOKEN"]);
    assert_eq!(hint_of(&keys[0]), "http://127.0.0.1:8080");
    assert_eq!(hint_of(&keys[1]), "••••••••");
    assert!(k.keys(&keys[1]).contains(&"Ctrl+e reveal".to_string()));
    assert_eq!(k.real_value("local", "http", "API_TOKEN"), None);
    // `masked` decides, not `secret`: a plain key masked for its name is
    // hidden and has no value here; the mask is never handed on.
    let env_rows = k.rows_at(&[p.clone(), vec![1]].concat(), 0, "");
    assert_eq!(
        texts(&env_rows),
        ["AWS_REGION", "MY_SECRET_THING", "DB_PASSWORD"]
    );
    assert_eq!(hint_of(&env_rows[1]), "••••••••");
    assert_eq!(k.real_value("local", "env", "MY_SECRET_THING"), None);
    let list = parse::env_entries(PROFILE_SHOW).unwrap();
    assert!(find_value(list.clone(), "http", "API_TOKEN").is_err());
    assert_eq!(
        find_value(list, "http", "baseUrl").as_deref(),
        Ok("http://127.0.0.1:8080")
    );
    assert_eq!(
        k.real_value("local", "http", "baseUrl").as_deref(),
        Some("http://127.0.0.1:8080")
    );
    // Ctrl+e: fetched again with --reveal.
    assert_eq!(
        k.toggle_env_reveal(&http, &waker()).as_deref(),
        Some("revealing…")
    );
    settle(&mut k, &http, "", |k| {
        hint_of(&k.rows_at(&http, 0, "")[1]) != "••••••••"
    });
    let keys = k.rows_at(&http, 0, "");
    assert_eq!(hint_of(&keys[1]), "fake-api-token-0000-abcd");
    assert!(k.keys(&keys[1]).contains(&"Ctrl+e hide".to_string()));
    assert!(k.real_value("local", "http", "API_TOKEN").is_some());
    // A plain key Kludge masks for its name: hidden, never copied as the
    // mask, shown once revealed.
    let env = [p.clone(), vec![1]].concat();
    let looks = |k: &KludgeSource| hint_of(&k.rows_at(&env, 0, "")[1]);
    assert_eq!(looks(&k), "fake-plain-but-looks-secret");
    assert!(k.real_value("local", "env", "MY_SECRET_THING").is_some());
    // Leaving the profile's keys masks them and drops the real values.
    settle(&mut k, &[4, 4, 0], "", |_| true);
    assert!(k.env.revealing().is_none());
    let held = &k.env.get("local").unwrap().entries;
    assert!(
        held.iter()
            .filter(|e| e.hide)
            .all(|e| e.value == "********")
    );
    assert!(held.iter().all(|e| !e.value.contains("fake-")));
    settle(&mut k, &env, "", |k| !loading(k, &env));
    assert_eq!(hint_of(&k.rows_at(&http, 0, "")[1]), "••••••••");
    assert_eq!(looks(&k), "••••••••", "masked although not a stored secret");
    assert_eq!(k.real_value("local", "env", "MY_SECRET_THING"), None);
    // Hiding the panel does too.
    settle(&mut k, &http, "", |_| true);
    k.toggle_env_reveal(&http, &waker());
    settle(&mut k, &http, "", |k| k.shows_secrets("local"));
    k.on_hide();
    assert!(!k.shows_secrets("local"));
    assert!(
        k.env
            .get("local")
            .unwrap()
            .entries
            .iter()
            .all(|e| !e.value.contains("fake-"))
    );
}

#[test]
fn a_key_is_edited_with_its_real_value_and_saved_over_stdin_with_its_part() {
    let (mut k, f) = fake();
    let p = env_level(&mut k, "local");
    let http = [p.clone(), vec![0]].concat();
    let token = k.rows_at(&http, 0, "").remove(1);
    let Action::Kludge(Op::EditKey(n)) = k.activate(&token) else {
        panic!("Enter edits")
    };
    assert_eq!(
        k.begin_edit(n, &waker()).as_deref(),
        Some("fetching API_TOKEN…")
    );
    let t = Instant::now();
    let got = loop {
        if let Some(v) = k.take_edit_value() {
            break v;
        }
        assert!(t.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(got.as_deref(), Ok("fake-api-token-0000-abcd"));
    assert!(
        calls(&f).contains(
            &["profile", "show", "local", "--http", "--reveal", "--json"]
                .map(String::from)
                .to_vec()
        )
    );
    let e = k.editing().unwrap();
    assert!(e.secret && !e.new && e.at.part == "http");
    let shows = |f: &Fake| {
        calls(f)
            .iter()
            .filter(|c| c.len() >= 2 && c[..2] == ["profile", "show"])
            .count()
    };
    let before = shows(&f);
    assert_eq!(
        k.save_edit("fake-new-value", &waker()).as_deref(),
        Some("saving API_TOKEN…")
    );
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("added NEW_KEY (secret)")
    );
    let inputs = f.inputs.lock().unwrap().clone();
    assert_eq!(
        inputs,
        [(
            [
                "profile",
                "set",
                "local",
                "API_TOKEN",
                "--http",
                "--secret",
                "--json"
            ]
            .map(String::from)
            .to_vec(),
            "fake-new-value".to_string()
        )]
    );
    assert!(calls(&f).iter().flatten().all(|a| a != "fake-new-value"));
    assert!(k.editing().is_none());
    // The profile's level loads again.
    settle(&mut k, &http, "", |_| shows(&f) > before);
    assert!(shows(&f) > before);
    settle(&mut k, &http, "", |k| !loading(k, &http));
    assert_eq!(texts(&k.rows_at(&http, 0, "")), ["baseUrl", "API_TOKEN"]);
}

#[test]
fn ctrl_n_adds_a_key_to_the_part_and_ctrl_backspace_deletes_on_a_second_press() {
    let (mut k, f) = fake();
    let p = env_level(&mut k, "local");
    // In `<name> env` the highlighted group picks the part.
    let groups = k.rows_at(&p, 0, "");
    assert!(k.begin_new(&p, Some(id_of(&groups[1]))));
    assert_eq!(k.editing().unwrap().at.part, "env");
    assert!(k.name_edit("2BAD").is_err());
    assert!(k.name_edit("A-B").is_err());
    k.name_edit("NEW_KEY").unwrap();
    k.toggle_edit_secret();
    k.toggle_edit_secret();
    k.save_edit("v", &waker());
    status_soon(&mut k);
    let set = &f.inputs.lock().unwrap()[0].0;
    assert_eq!(
        set,
        &[
            "profile", "set", "local", "NEW_KEY", "--env", "--plain", "--json"
        ]
        .map(String::from)
        .to_vec()
    );
    // In the HTTP group: --http. Not in a profile's keys: nothing.
    let http = [p.clone(), vec![0]].concat();
    settle(&mut k, &http, "", |k| !loading(k, &http));
    assert!(k.begin_new(&http, None));
    assert_eq!(k.editing().unwrap().at.part, "http");
    k.cancel_edit();
    assert!(!k.begin_new(&[1], None));
    // Delete: the first press only asks.
    let env = [p.clone(), vec![1]].concat();
    settle(&mut k, &env, "", |k| !loading(k, &env));
    let gone = k.rows_at(&env, 0, "").remove(1);
    assert_eq!(texts(std::slice::from_ref(&gone)), ["MY_SECRET_THING"]);
    assert_eq!(
        k.delete_key(id_of(&gone), &waker()).as_deref(),
        Some("Ctrl+Backspace again within 3 s to delete MY_SECRET_THING")
    );
    assert!(
        !calls(&f)
            .iter()
            .any(|c| c.len() >= 2 && c[..2] == ["profile", "unset"])
    );
    k.delete_key(id_of(&gone), &waker());
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("deleted MY_SECRET_THING")
    );
    let unset = [
        "profile",
        "unset",
        "local",
        "MY_SECRET_THING",
        "--env",
        "--json",
    ];
    assert!(calls(&f).contains(&unset.map(String::from).to_vec()));
}

#[test]
fn an_older_kludge_shows_only_the_newer_kludge_row_in_a_profiles_keys() {
    let (mut k, f) = fake_kludge(true);
    let p = env_level(&mut k, "local");
    let rows = k.rows_at(&p, 0, "");
    assert_eq!(texts(&rows), [format!("({NEEDS_NEWER})")]);
    assert_eq!(k.activate(&rows[0]), Action::Nothing);
    assert!(!k.begin_new(&p, None));
    assert_eq!(k.toggle_env_reveal(&p, &waker()), None);
    assert!(
        !calls(&f)
            .iter()
            .any(|c| c.len() >= 2
                && (c[..2] == ["profile", "set"] || c[..2] == ["profile", "unset"]))
    );
}

/// Live (3.9.0), against the installed `kludge` and a SCRATCH store only:
/// run the test binary with `KLUDGE_DB_PATH`, `XDG_RUNTIME_DIR` and `HOME`
/// pointing into a scratch directory (`HOME` holding `Downloads/` and
/// `Desktop/` with collections to offer) and a server on 127.0.0.1:8080
/// for the collection run. Refuses the real store. Imports a curl command
/// and a file, links a Bruno folder, runs `Fake Postman`, and shows what
/// the profile verbs say. `<test binary> kludge_live_scratch --ignored
/// --nocapture`.
#[test]
#[ignore]
fn kludge_live_scratch_imports_a_run_and_profile_env() {
    let db = std::env::var("KLUDGE_DB_PATH").expect("KLUDGE_DB_PATH: a scratch store");
    let home = std::env::var("HOME").unwrap();
    // Never a real home (`/Users/<name>`) or the store under it.
    assert!(
        db.starts_with(&home) && Path::new(&home).parent() != Some(Path::new("/Users")),
        "a scratch HOME and store only"
    );
    let bin = detect().expect("kludge installed");
    // HTTP (its own tree since 3.18.0): Collections is its row 1.
    let mut k = crate::sources::http::new(bin);
    assert_eq!(k.home.as_deref(), Some(Path::new(&home)));
    settle(&mut k, &[], "", |k| k.active.is_some());
    settle(&mut k, &[1], "", |k| !loading(k, &[1]));
    eprintln!("HTTP: {:?}", texts(&k.rows_at(&[1], 0, "")));
    // Import curl (3.11.0: the form), the command on stdin.
    k.set_clipboard_curl(Some("curl http://127.0.0.1:8080/ping".into()));
    let row = k.rows_at(&[], 0, "").remove(5);
    eprintln!("Import curl row hint: {}", hint_of(&row));
    assert_eq!(k.activate(&row), Action::Http(Op::ImportForm));
    open_form(&mut k, None, "");
    if k.import_support().is_some_and(form::Support::newer) {
        k.form_mut().unwrap().collection = "Fake curl".into();
    }
    k.submit_form(&waker()).unwrap();
    eprintln!("imported: {:?}", imported_soon(&mut k).map(|i| i.path));
    // Import file…: what the scratch Downloads and Desktop offer.
    settle(&mut k, &[1], "", |k| !loading(k, &[1]));
    let level = [7];
    settle(&mut k, &level, "", |k| {
        !texts(&k.rows_at(&level, 0, ""))[0].starts_with("(looking")
    });
    let rows = k.rows_at(&level, 0, "");
    for r in &rows {
        eprintln!(
            "candidate: {} | {}",
            texts(std::slice::from_ref(r))[0],
            hint_of(r)
        );
    }
    for r in rows
        .iter()
        .filter(|r| !matches!(r, Row::Node { dim: true, .. }))
    {
        let op = k.ctrl_enter(id_of(r));
        let id = match op {
            Some(Op::Link(n)) => k.start_linked(n, &waker()),
            _ => match k.activate(r) {
                Action::Http(Op::Run(n)) => k.start_run(n, &waker()),
                _ => None,
            },
        }
        .unwrap();
        let d = finished(&mut k, id);
        eprintln!("{}: {:?}\n{}", d.title, d.body_state(), shown(&d));
        eprintln!("footer: {:?}", status_soon(&mut k));
    }
    // A collection run against the throwaway server.
    settle(&mut k, &[1], "", |k| !loading(k, &[1]));
    let http = k.rows_at(&[1], 0, "");
    eprintln!("HTTP now: {:?}", texts(&http));
    let fake = http
        .iter()
        .find(|r| texts(std::slice::from_ref(*r))[0] == "Fake Postman")
        .expect("the imported collection");
    let Some(Op::Run(n)) = k.ctrl_enter(id_of(fake)) else {
        panic!()
    };
    let id = k.start_run(n, &waker()).unwrap();
    let d = finished(&mut k, id);
    eprintln!("{}: {:?}\n{}", d.title, d.body_state(), shown(&d));
    eprintln!("footer: {:?}", status_soon(&mut k));
    // Profile env: what this Kludge says (5.18.0: needs a newer one).
    let p = env_level(&mut k, "local");
    eprintln!("local env: {:?}", texts(&k.rows_at(&p, 0, "")));
}

/// Live (3.9.0, Kludge 5.19.0), a SCRATCH store only (as above), with a
/// profile `pluck-scratch` made there from fake values. Shows its keys
/// masked and revealed, edits a secret (its real value fetched first),
/// adds a plain and a secret key, deletes one on the second press and
/// deletes it again (the missing-key error). Prints key names and states,
/// never a value.
#[test]
#[ignore]
fn kludge_live_scratch_profile_env() {
    let db = std::env::var("KLUDGE_DB_PATH").expect("KLUDGE_DB_PATH: a scratch store");
    let home = std::env::var("HOME").unwrap();
    assert!(
        db.starts_with(&home) && Path::new(&home).parent() != Some(Path::new("/Users")),
        "a scratch HOME and store only"
    );
    let mut k = KludgeSource::new(detect().expect("kludge installed"));
    let p = env_level(&mut k, "pluck-scratch");
    let http = [p.clone(), vec![0]].concat();
    let env = [p.clone(), vec![1]].concat();
    let states = |k: &KludgeSource, path: &[usize]| -> Vec<String> {
        k.rows_at(path, 0, "")
            .iter()
            .map(|r| {
                let key = texts(std::slice::from_ref(r))[0].clone();
                let shown = if hint_of(r) == super::super::mask(KLUDGE_MASK) {
                    "hidden"
                } else {
                    "shown"
                };
                format!("{key}: {shown}")
            })
            .collect()
    };
    eprintln!("levels: {:?}", texts(&k.rows_at(&p, 0, "")));
    eprintln!("masked  HTTP {:?}", states(&k, &http));
    eprintln!("masked  Env  {:?}", states(&k, &env));
    for (part, key) in [("http", "API_TOKEN"), ("env", "DB_PASSWORD")] {
        assert_eq!(k.real_value("pluck-scratch", part, key), None, "{key}");
    }
    // Ctrl+e: --reveal.
    k.toggle_env_reveal(&http, &waker());
    settle(&mut k, &http, "", |k| k.shows_secrets("pluck-scratch"));
    eprintln!("revealed HTTP {:?}", states(&k, &http));
    eprintln!("revealed Env  {:?}", states(&k, &env));
    let token = k.real_value("pluck-scratch", "http", "API_TOKEN").unwrap();
    assert!(token.starts_with("fake-") && token != KLUDGE_MASK);
    // Leaving masks again.
    settle(&mut k, &[4, 4, 0], "", |_| true);
    settle(&mut k, &http, "", |k| !loading(k, &http));
    eprintln!("left     HTTP {:?}", states(&k, &http));
    assert!(
        k.env
            .get("pluck-scratch")
            .unwrap()
            .entries
            .iter()
            .all(|e| !e.value.starts_with("fake-"))
    );
    // Enter on API_TOKEN: its real value, then a save over stdin.
    let row = k
        .rows_at(&http, 0, "")
        .into_iter()
        .find(|r| texts(std::slice::from_ref(r))[0] == "API_TOKEN")
        .unwrap();
    let Action::Kludge(Op::EditKey(n)) = k.activate(&row) else {
        panic!()
    };
    k.begin_edit(n, &waker());
    let t = Instant::now();
    let got = loop {
        if let Some(v) = k.take_edit_value() {
            break v;
        }
        assert!(t.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(5));
    };
    let v = got.unwrap();
    assert!(
        v.starts_with("fake-") && v != KLUDGE_MASK,
        "pre-filled with the real value"
    );
    eprintln!(
        "edit API_TOKEN: pre-filled with the real value ({} chars)",
        v.len()
    );
    k.save_edit("fake-updated-3333", &waker());
    eprintln!("save: {:?}", status_soon(&mut k));
    // Ctrl+n: a plain Env key, then a secret HTTP one.
    settle(&mut k, &env, "", |k| !loading(k, &env));
    assert!(k.begin_new(&env, None));
    k.name_edit("PLUCK_LIVE_PLAIN").unwrap();
    k.save_edit("fake-plain-1", &waker());
    eprintln!("add plain: {:?}", status_soon(&mut k));
    settle(&mut k, &http, "", |k| !loading(k, &http));
    assert!(k.begin_new(&http, None));
    k.name_edit("PLUCK_LIVE_SECRET").unwrap();
    k.toggle_edit_secret();
    k.save_edit("fake-secret-1", &waker());
    eprintln!("add secret: {:?}", status_soon(&mut k));
    settle(&mut k, &http, "", |k| {
        !loading(k, &http) && k.rows_at(&http, 0, "").len() > 2
    });
    settle(&mut k, &env, "", |k| !loading(k, &env));
    eprintln!("now HTTP {:?}", states(&k, &http));
    eprintln!("now Env  {:?}", states(&k, &env));
    // Delete PLUCK_LIVE_PLAIN: the first press asks, the second deletes;
    // the same row again is the missing-key error.
    let row = k
        .rows_at(&env, 0, "")
        .into_iter()
        .find(|r| texts(std::slice::from_ref(r))[0] == "PLUCK_LIVE_PLAIN")
        .expect("the key just added");
    let id = id_of(&row);
    eprintln!("delete 1: {:?}", k.delete_key(id, &waker()));
    k.delete_key(id, &waker());
    eprintln!("delete 2: {:?}", status_soon(&mut k));
    k.delete_key(id, &waker());
    k.delete_key(id, &waker());
    eprintln!("delete again: {:?}", status_soon(&mut k));
}

// ───────── 3.10.0: a DB table's rows and values ─────────

/// The path of table `name`'s level under DB.
pub(crate) fn db_table(k: &mut KludgeSource, name: &str) -> Vec<usize> {
    settle(k, &[5], "", |k| !loading(k, &[5]));
    let rows = k.rows_at(&[5], 0, "");
    let i = rows
        .iter()
        .position(|r| texts(std::slice::from_ref(r))[0] == name)
        .expect("the table");
    vec![5, i]
}

/// The rows at `path` for `q` once nothing is loading (2 s at most).
pub(crate) fn rows_of(k: &mut KludgeSource, path: &[usize], q: &str) -> Vec<Row> {
    settle(k, path, q, |k| {
        !texts(&k.rows_at(path, 0, q))
            .iter()
            .any(|t| t == "(loading…)" || t == "(searching…)")
    });
    k.rows_at(path, 0, q)
}

/// The detail of `id` once it is not loading (2 s at most).
pub(crate) fn loaded(k: &mut KludgeSource, id: u64) -> Detail {
    let t = Instant::now();
    loop {
        k.receive();
        let d = k.detail(id).expect("a detail");
        if d.body != Body::Loading || t.elapsed() > Duration::from_secs(2) {
            return d;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub(crate) fn args(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn a_db_table_is_a_level_of_its_rows_paged_and_filtered_by_key_prefix() {
    let (mut k, f) = fake();
    settle(&mut k, &[5], "", |k| !loading(k, &[5]));
    let tables = k.rows_at(&[5], 0, "");
    assert_eq!(tables.len(), 7, "6 tables and Help");
    assert!(texts(&tables).iter().all(|t| !t.starts_with("fts_")));
    assert!(
        matches!(&tables[0], Row::Node { child: Some(0), .. }),
        "a table is a level"
    );
    // Typed at the DB level: tables by name, still levels.
    let hits = k.rows_at(&[5], 0, "env/");
    assert_eq!(texts(&hits), ["env/history", "env/meta", "env/profiles"]);
    let Action::Descend(i) = k.activate(&hits[2]) else {
        panic!("Enter opens the table")
    };
    let p = vec![5, i];
    assert_eq!(
        k.crumbs(&p).last().unwrap(),
        "env/profiles · 6 rows  3.2 KiB  (config)"
    );
    let rows = rows_of(&mut k, &p, "");
    assert_eq!(texts(&rows), ["dev", "local", "more…"]);
    assert!(hint_of(&rows[0]).starts_with(r#"489 B · {"cookies":[],"env":[{"key":"AWS_REGION""#));
    assert!(hint_of(&rows[0]).ends_with("..."), "Kludge's cut");
    assert!(calls(&f).contains(&args(&[
        "db",
        "rows",
        "env/profiles",
        "-n",
        "200",
        "--json"
    ])));
    assert_eq!(k.keys(&rows[0]), ["Enter value", "Ctrl+c copy key"]);
    assert_eq!(k.keys(&rows[2]), ["Enter load more"]);
    // more…: the next page, after the last key shown, where the row was.
    let more = |k: &mut KludgeSource, row: &Row| {
        let Action::Kludge(Op::More(n)) = k.activate(row) else {
            panic!("Enter on more… loads the next page")
        };
        k.more_rows(n, &waker());
    };
    more(&mut k, &rows[2]);
    let rows = rows_of(&mut k, &p, "");
    assert_eq!(
        texts(&rows),
        ["dev", "local", "pluck-scratch", "prod", "more…"]
    );
    assert_eq!(hint_of(&rows[2]), "833 B · ••••••••", "masked: hidden");
    more(&mut k, &rows[4]);
    let rows = rows_of(&mut k, &p, "");
    assert_eq!(
        texts(&rows),
        ["dev", "local", "pluck-scratch", "prod", "qa", "sandbox"]
    );
    for after in ["local", "prod"] {
        assert!(calls(&f).contains(&args(&[
            "db",
            "rows",
            "env/profiles",
            "-n",
            "200",
            "--after",
            after,
            "--json"
        ])));
    }
    // Typing: a key prefix Kludge filters by, once typing pauses.
    assert_eq!(texts(&rows_of(&mut k, &p, "p")), ["pluck-scratch", "prod"]);
    assert!(calls(&f).contains(&args(&[
        "db",
        "rows",
        "env/profiles",
        "--prefix",
        "p",
        "-n",
        "200",
        "--json"
    ])));
    assert_eq!(
        texts(&rows_of(&mut k, &p, "zz")),
        ["(no key starts with zz)"]
    );
    // Ctrl+r lists it again.
    let listed = |f: &Fake| {
        calls(f)
            .iter()
            .filter(|c| c.len() >= 2 && c[..2] == ["db", "rows"])
            .count()
    };
    let before = listed(&f);
    k.reload(&p);
    rows_of(&mut k, &p, "");
    assert_eq!(listed(&f), before + 1);
    // Read-only: only `db list` and `db rows` ran.
    assert!(
        calls(&f)
            .iter()
            .filter(|c| c[0] == "db")
            .all(|c| c[1] == "list" || c[1] == "rows")
    );
}

#[test]
fn binary_keys_go_back_to_kludge_as_they_are_and_time_keys_read_as_utc() {
    let (mut k, f) = fake();
    let p = db_table(&mut k, "http/history");
    let rows = rows_of(&mut k, &p, "");
    assert_eq!(
        texts(&rows),
        ["hex:00065f6bb26479e1", "hex:00065f6bb264b9d1"]
    );
    assert_eq!(
        hint_of(&rows[0]),
        "2026-11-04 04:20:19 UTC · 1.3 KiB · ••••••••"
    );
    let Action::Detail(id) = k.activate(&rows[0]) else {
        panic!()
    };
    k.open_detail(id, &waker());
    assert!(loaded(&mut k, id).body.has_secret(), "a masked header");
    assert!(calls(&f).contains(&args(&[
        "db",
        "get",
        "http/history",
        "hex:00065f6bb26479e1",
        "--json"
    ])));
    // Half a byte typed: Kludge gets whole bytes, the rows the whole text.
    assert_eq!(
        texts(&rows_of(&mut k, &p, "hex:00065f6bb264b")),
        ["hex:00065f6bb264b9d1"]
    );
    assert!(calls(&f).contains(&args(&[
        "db",
        "rows",
        "http/history",
        "--prefix",
        "hex:00065f6bb264",
        "-n",
        "200",
        "--json"
    ])));
}

#[test]
fn a_newer_key_prefix_kills_the_listing_it_replaces() {
    let (mut k, f) = fake();
    let p = db_table(&mut k, "env/profiles");
    rows_of(&mut k, &p, "");
    let node = k.resolve(&p).unwrap();
    settle(&mut k, &p, "slow", |_| {
        calls(&f)
            .iter()
            .any(|c| c.get(4).is_some_and(|a| a == "slow"))
    });
    assert_eq!(texts(&k.rows_at(&p, 0, "slow")), ["(loading…)"]);
    let slow = k.db[&node].cancel.clone().expect("the slow listing runs");
    assert_eq!(texts(&rows_of(&mut k, &p, "de")), ["dev"]);
    assert!(slow.load(Ordering::Relaxed), "its call was killed");
    // Leaving the source's levels behind (a profile change) kills too.
    settle(&mut k, &p, "slow", |k| k.db[&node].loading);
    let slow = k.db[&node].cancel.clone().unwrap();
    k.set_profile("dev");
    assert!(slow.load(Ordering::Relaxed));
    assert!(k.db.is_empty());
}

#[test]
fn a_db_value_is_masked_until_ctrl_e_fetches_it_with_reveal() {
    let (mut k, f) = fake();
    let p = db_table(&mut k, "env/profiles");
    let rows = rows_of(&mut k, &p, "pluck-");
    assert_eq!(texts(&rows), ["pluck-scratch"]);
    let Action::Detail(id) = k.activate(&rows[0]) else {
        panic!("Enter shows the value")
    };
    k.open_detail(id, &waker());
    let d = loaded(&mut k, id);
    assert_eq!(d.title, "pluck-scratch");
    assert!(d.body.has_secret(), "drawn hidden");
    let looks = shown(&d);
    assert!(looks.starts_with("••••••••") && looks.ends_with("masked by Kludge"));
    // Kludge's stderr line on a masked answer is not an error.
    assert!(!looks.contains("secret values masked"));
    assert!(calls(&f).contains(&args(&[
        "db",
        "get",
        "env/profiles",
        "pluck-scratch",
        "--json"
    ])));
    assert!(k.can_reveal(id));
    assert_eq!(k.db_value_here(id), None, "the mask is never copied");
    assert!(real_db_value(parse::db_value(DB_GET).unwrap()).is_err());
    // Ctrl+e: fetched again with --reveal.
    k.reveal(id, true, &waker());
    let d = loaded(&mut k, id);
    assert_eq!(d.title, "pluck-scratch (revealed)");
    let Body::Rich { spans, .. } = &d.body else {
        panic!("a secret span")
    };
    // 3.21.0: JSON, formatted; every piece of it still a secret.
    assert!(spans.len() > 1, "formatted");
    assert!(
        spans
            .iter()
            .filter(|s| !s.text.trim().is_empty())
            .all(|s| s.secret)
    );
    assert!(spans.iter().any(|s| s.text.contains("fake-api-token-1234")));
    assert!(calls(&f).contains(&args(&[
        "db",
        "get",
        "env/profiles",
        "pluck-scratch",
        "--reveal",
        "--json"
    ])));
    let real = k.db_value_here(id).unwrap();
    assert!(real.contains("fake-db-password-5678") && !real.contains("********"));
    // Ctrl+e again: masked, the real value gone.
    k.reveal(id, false, &waker());
    assert_eq!(k.detail(id).unwrap().title, "pluck-scratch");
    assert_eq!(k.db_value_here(id), None);
    // Revealed, then closed (Esc, or the panel hiding): all of it goes.
    k.reveal(id, true, &waker());
    loaded(&mut k, id);
    k.close_detail(id);
    assert_eq!(k.db_value_here(id), None);
    assert!(k.details.is_empty());
    // A plain row: its text, nothing to reveal, the value is what Ctrl+c
    // copies.
    let rows = rows_of(&mut k, &p, "");
    let Action::Detail(plain) = k.activate(&rows[0]) else {
        panic!()
    };
    k.open_detail(plain, &waker());
    let d = loaded(&mut k, plain);
    // 3.21.0: JSON, pretty and coloured; nothing in it a secret but what
    // a send's body would mask.
    let Body::Rich { spans, .. } = &d.body else {
        panic!("formatted: {:?}", d.body)
    };
    assert!(
        spans
            .iter()
            .any(|s| s.text == "\"cookies\"" && s.tone == crate::sources::Tone::Key)
    );
    assert!(!k.can_reveal(plain));
    assert!(k.db_value_here(plain).is_some());
}

#[test]
fn a_big_db_value_is_cut_in_the_view_but_whole_for_ctrl_c_and_a_missing_key_says_so() {
    let (mut k, _) = fake();
    let row = |k: &mut KludgeSource, key: &str| {
        k.insert(Built::leaf(
            key,
            "",
            Item::DbRow {
                table: "env/profiles".into(),
                key: key.into(),
                masked: false,
            },
        )) as u64
    };
    let big = row(&mut k, "big");
    k.open_detail(big, &waker());
    let Body::Text { text, truncated } = loaded(&mut k, big).body else {
        panic!("text")
    };
    assert_eq!((text.len(), truncated), (CAP, true));
    assert_eq!(k.db_value_here(big).map(|v| v.len()), Some(CAP + CAP / 2));
    let nope = row(&mut k, "nope");
    k.open_detail(nope, &waker());
    assert_eq!(
        loaded(&mut k, nope).body,
        Body::Failed("no row `nope` in `env/profiles` (exit 1)".into())
    );
}

#[test]
fn an_older_kludge_shows_only_the_newer_kludge_row_in_a_table() {
    let (mut k, f) = fake_kludge(true);
    let p = db_table(&mut k, "env/profiles");
    let rows = rows_of(&mut k, &p, "");
    assert_eq!(texts(&rows), [format!("({NEEDS_NEWER})")]);
    assert_eq!(k.activate(&rows[0]), Action::Nothing);
    // Typing changes nothing about it.
    assert_eq!(
        texts(&rows_of(&mut k, &p, "de")),
        [format!("({NEEDS_NEWER})")]
    );
    let id = k.insert(Built::leaf(
        "dev",
        "",
        Item::DbRow {
            table: "env/profiles".into(),
            key: "dev".into(),
            masked: true,
        },
    )) as u64;
    k.open_detail(id, &waker());
    assert_eq!(loaded(&mut k, id).body, Body::Failed(NEEDS_NEWER.into()));
    assert!(
        calls(&f)
            .iter()
            .any(|c| c.len() >= 2 && c[..2] == ["db", "get"])
    );
}

/// Live (3.10.0, Kludge 6.2.0), a SCRATCH store only (as above), holding
/// a profile `pluck-scratch` with fake secrets (`API_TOKEN`,
/// `DB_PASSWORD`) and a sent fake curl request (`http/history`). DB lists
/// the tables; each table's level its rows; each value masked or plain,
/// then revealed, and the revealed value compared with `kludge db get
/// --reveal` and the fake secrets; `Ctrl+c` only with `PLUCK_ISOLATED`
/// set (the system clipboard, and so the running Pluck's history, is
/// never written); `http/history`'s binary keys and a half-byte prefix.
/// Prints names, keys, sizes and yes/no answers, never a value or a
/// preview.
#[test]
#[ignore]
fn kludge_live_scratch_db_rows() {
    let db = std::env::var("KLUDGE_DB_PATH").expect("KLUDGE_DB_PATH: a scratch store");
    let home = std::env::var("HOME").unwrap();
    assert!(
        db.starts_with(&home) && Path::new(&home).parent() != Some(Path::new("/Users")),
        "a scratch HOME and store only"
    );
    let bin = detect().expect("kludge installed");
    let direct = Bin(bin.clone());
    let mut k = KludgeSource::new(bin);
    let t = Instant::now();
    settle(&mut k, &[5], "", |k| !loading(k, &[5]));
    eprintln!("db list in {} ms", t.elapsed().as_millis());
    let tables = k.rows_at(&[5], 0, "");
    eprintln!("tables: {:?}", texts(&tables));
    for name in ["env/profiles", "http/collections", "http/history"] {
        let Some(i) = tables
            .iter()
            .position(|r| texts(std::slice::from_ref(r))[0] == name)
        else {
            eprintln!("{name}: not in the scratch store");
            continue;
        };
        let p = vec![5, i];
        let t = Instant::now();
        let rows = rows_of(&mut k, &p, "");
        eprintln!(
            "{} in {} ms",
            k.crumbs(&p).last().unwrap(),
            t.elapsed().as_millis()
        );
        for r in &rows {
            let Some(node) = k.node_of(id_of(r)).cloned() else {
                eprintln!("  dim row: {}", hint_of(r));
                continue;
            };
            let Item::DbRow { table, key, masked } = &node.item else {
                eprintln!("  {}", node.text);
                continue;
            };
            let hint = hint_of(r);
            let size: Vec<&str> = hint
                .split(" · ")
                .filter(|w| !w.starts_with(['{', '[']))
                .collect();
            eprintln!("  {key}  {}  preview masked: {masked}", size.join(" · "));
            let id = id_of(r);
            let t = Instant::now();
            k.open_detail(id, &waker());
            let d = loaded(&mut k, id);
            let what = match &d.body {
                Body::Text { text, truncated } => {
                    format!("plain, {} B, cut {truncated}", text.len())
                }
                Body::Rich { .. } => "masked by Kludge, drawn hidden".to_string(),
                Body::Failed(e) => format!("failed: {e}"),
                Body::Loading => "still loading".to_string(),
            };
            eprintln!("    value: {what} ({} ms)", t.elapsed().as_millis());
            if !k.can_reveal(id) {
                continue;
            }
            assert_eq!(
                k.db_value_here(id),
                None,
                "{key}: no real value before Ctrl+e"
            );
            // Ctrl+e, then what Ctrl+c would copy against Kludge's own
            // `--reveal` answer.
            k.reveal(id, true, &waker());
            loaded(&mut k, id);
            let real = k.db_value_here(id).expect("revealed");
            let theirs = get_value(&direct, table, key, true).expect("db get --reveal");
            assert!(!theirs.masked);
            eprintln!(
                "    revealed: {} B, the same as `db get --reveal`: {}, the mask gone: {}",
                real.len(),
                real == theirs.value,
                !real.contains(KLUDGE_MASK)
            );
            if key == "pluck-scratch" {
                let fakes = ["fake-api-token-1234", "fake-db-password-5678"];
                eprintln!(
                    "    the fake secrets: in the revealed value {}, in the masked one {}",
                    fakes.iter().all(|f| real.contains(f)),
                    match get_value(&direct, table, key, false) {
                        Ok(v) => fakes.iter().any(|f| v.value.contains(f)),
                        Err(e) => panic!("{e}"),
                    }
                );
            }
            if crate::store::isolated() {
                eprintln!("    Ctrl+c revealed: {:?}", k.copy_detail(id, &waker()));
                k.close_detail(id);
                // Not revealed: Ctrl+c fetches with --reveal.
                k.open_detail(id, &waker());
                loaded(&mut k, id);
                eprintln!("    Ctrl+c masked: {:?}", k.copy_detail(id, &waker()));
                eprintln!("    then: {:?}", status_soon(&mut k));
            }
            k.close_detail(id);
            assert_eq!(k.db_value_here(id), None, "dropped on close");
        }
        if name == "http/history"
            && let Some(first) = rows
                .first()
                .map(|r| texts(std::slice::from_ref(r))[0].clone())
        {
            // Half a byte past whole ones: Kludge gets whole bytes.
            let q: String = first.chars().take(first.len() - 3).collect();
            let hits = texts(&rows_of(&mut k, &p, &q));
            eprintln!(
                "  prefix of {} hex digits: {} rows, all starting with it: {}",
                q.len() - 4,
                hits.len(),
                hits.iter().all(|h| h.starts_with(&q))
            );
        } else if rows.len() > 1 {
            let q = texts(&rows[..1])[0].chars().take(2).collect::<String>();
            eprintln!("  prefix {q}: {:?}", texts(&rows_of(&mut k, &p, &q)));
        }
    }
}

// ───────── 3.11.1: the searches, Ask Kludge… ─────────

/// The calls whose first two words are `verb`.
/// `calls_of` once there is one (a detail's call runs on a thread).
pub(crate) fn called(f: &Fake, verb: [&str; 2]) -> Vec<String> {
    let t = Instant::now();
    loop {
        if let Some(c) = calls_of(f, verb).pop() {
            return c;
        }
        assert!(t.elapsed() < Duration::from_secs(2), "no {verb:?} call");
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub(crate) fn calls_of(f: &Fake, verb: [&str; 2]) -> Vec<Vec<String>> {
    f.calls
        .lock()
        .unwrap()
        .iter()
        .filter(|c| c.len() >= 2 && c[..2] == verb)
        .cloned()
        .collect()
}

/// The rows of `path` for `q` once nothing in them is searching.
pub(crate) fn searched(k: &mut KludgeSource, path: &[usize], q: &str) -> Vec<Row> {
    settle(k, path, q, |k| {
        !texts(&k.rows_at(path, 0, q))
            .iter()
            .any(|t| t.contains("searching"))
    });
    k.rows_at(path, 0, q)
}

/// Each row's tag (`Code · function 0.62`).
pub(crate) fn tags(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .map(|r| match r {
            Row::Node { tag, .. } => tag.clone(),
            _ => unreachable!(),
        })
        .collect()
}

/// What a detail view shows, its dim pieces in brackets.
pub(crate) fn body_text(b: &Body) -> String {
    match b {
        Body::Text { text, .. } | Body::Failed(text) => text.clone(),
        Body::Rich { spans, .. } => spans
            .iter()
            .map(|s| {
                if s.dim {
                    format!("[{}]", s.text)
                } else {
                    s.text.clone()
                }
            })
            .collect(),
        Body::Loading => "(loading)".into(),
    }
}

#[test]
fn every_search_level_runs_its_verb_on_the_typed_text_and_lists_the_hits() {
    let (mut k, f) = fake();
    settle(&mut k, &[2], "", |k| !loading(k, &[2]));
    for (path, verb, q, want, prompt) in [
        (
            [2, 0],
            ["notes", "search"],
            "codelldb",
            "# Rust — codelldb",
            "type to search notes (their text)",
        ),
        (
            [2, 1],
            ["notes", "search"],
            "debugger",
            "repo: python",
            "type to search notes (by meaning)",
        ),
        (
            [0, 0],
            ["kg", "search"],
            "fibonacci",
            "main",
            "type to search code",
        ),
        (
            [0, 1],
            ["kg", "symbol"],
            "mai",
            "main",
            "type to search code (a symbol name)",
        ),
    ] {
        assert_eq!(
            texts(&k.rows_at(&path, 0, "")),
            [format!("({prompt})")],
            "{path:?} with nothing typed"
        );
        let rows = searched(&mut k, &path, q);
        let ran = calls_of(&f, verb);
        assert!(
            ran.iter().any(|c| c[2] == q),
            "{path:?}: {verb:?} ran on {q:?}: {ran:?}"
        );
        assert!(
            texts(&rows).contains(&want.to_string()),
            "{path:?}: {:?}",
            texts(&rows)
        );
        assert!(
            rows.iter()
                .all(|r| matches!(r, Row::Node { dim: false, .. })),
            "hits only: {:?}",
            texts(&rows)
        );
    }
    // The related search is the vector one.
    assert!(
        calls_of(&f, ["notes", "search"])
            .iter()
            .any(|c| c[2] == "debugger" && c.contains(&"--related".to_string()))
    );
}

#[test]
fn an_empty_or_failed_search_says_why_and_offers_the_embeddings_check() {
    let (mut k, f) = fake();
    settle(&mut k, &[2], "", |k| !loading(k, &[2]));
    let check = "   Enter: check embeddings";
    let model = "/tmp/pluck-scratch/home/.kludge/models/bge-small-en-v1.5";
    for (path, q, want) in [
        // Kludge's own note, as it said it.
        (
            [2, 0],
            "zzzz",
            "(notes search: nothing matches `zzzz`)".to_string(),
        ),
        // 6.8.0's related search fails when the embedder does not
        // answer, the model is missing or the dimensions differ.
        (
            [2, 1],
            "down",
            format!(
                "(notes search --related: embed: error sending request for url \
                 (http://localhost:11434/api/embeddings) (exit 1){check})"
            ),
        ),
        (
            [2, 1],
            "mismatch",
            format!(
                "(notes search --related: sqlite search: `notes/items` holds 768-dim \
                 embeddings, the query has 2048 (exit 1){check})"
            ),
        ),
        (
            [2, 1],
            "nomodel",
            format!(
                "(notes search --related: embeddings unavailable: bundled embedder init: \
                 missing {model}/model.onnx; run `kludge fetch-models` or drop the bundle \
                 into {model} (exit 1){check})"
            ),
        ),
        (
            [0, 0],
            "mismatch",
            format!(
                "(kludge: search failed: vec search: sqlite search: `coder/index/chunks` \
                 holds 768-dim embeddings, the query has 2048 (exit 1){check})"
            ),
        ),
        // 6.6.0's code search when the embedder did not answer.
        (
            [0, 0],
            "down66",
            format!(
                "(kludge: search failed: error sending request for url \
                 (http://localhost:11434/api/embeddings) (exit 1){check})"
            ),
        ),
        ([0, 0], "zzzz", format!("(no hits{check})")),
        ([0, 1], "zzzz", "(no hits)".to_string()),
    ] {
        let rows = searched(&mut k, &path, q);
        assert_eq!(texts(&rows), [want], "{path:?} {q}");
    }
    // An embedding search's row runs `kludge embeddings check`.
    let rows = searched(&mut k, &[2, 1], "down");
    let Action::Kludge(Op::Run(n)) = k.activate(&rows[0]) else {
        panic!("Enter on the row runs the check")
    };
    assert_eq!(k.keys(&rows[0]), ["Enter check embeddings"]);
    let id = k.start_run(n, &waker()).unwrap();
    let d = finished(&mut k, id);
    assert_eq!(d.title, "kludge embeddings check");
    assert!(
        body_text(&d.body).starts_with(NEEDS_NEWER),
        "6.6.0 has no check"
    );
    *f.check.lock().unwrap() = CheckMode::Ok;
    let id = k.start_run(n, &waker()).unwrap();
    let d = finished(&mut k, id);
    assert!(
        body_text(&d.body).starts_with("embedder  ollama nomic-embed-text (768-dim), probe ok"),
        "{}",
        body_text(&d.body)
    );
    assert_eq!(
        calls_of(&f, ["embeddings", "check"]).last().unwrap(),
        &["embeddings", "check", "--json"]
    );
    // Nothing indexed: the code search says so (`kg roots`).
    f.unindexed.store(true, Ordering::Relaxed);
    k.reload(&[0, 0]);
    assert_eq!(
        texts(&searched(&mut k, &[0, 0], "zzzz")),
        ["(nothing indexed yet: Search code › Index)"]
    );
    f.unindexed.store(false, Ordering::Relaxed);
    // Vectors unavailable (6.8.0's code search), the text hits instead:
    // the note on top, then the hits; never an error or an empty answer.
    for (q, why) in [
        (
            "down",
            "error sending request for url (http://localhost:1/api/embeddings)".to_string(),
        ),
        (
            "nomodel",
            format!(
                "bundled embedder init: missing {model}/model.onnx; run `kludge \
                 fetch-models` or drop the bundle into {model}"
            ),
        ),
    ] {
        let rows = searched(&mut k, &[0, 0], q);
        let t = texts(&rows);
        assert_eq!(
            t[0],
            format!("(kludge: vectors unavailable: {why}; text matches only{check})")
        );
        assert_eq!(&t[1..], ["main", "main.py"], "then the hits");
        let Action::Kludge(Op::Run(_)) = k.activate(&rows[0]) else {
            panic!("Enter on the note checks embeddings")
        };
    }
    // The same, should the related search fall back one day.
    let t = texts(&searched(&mut k, &[2, 1], "fallback"));
    assert!(
        t[0].starts_with("(kludge: vectors unavailable: ") && t[0].ends_with(&format!("{check})"))
    );
    assert!(
        t.len() > 1 && !t[1].starts_with('('),
        "then the hits: {t:?}"
    );
    // The code index re-embedding: Kludge's note, the hits it has.
    let t = texts(&searched(&mut k, &[0, 0], "upgrading"));
    assert_eq!(
        t,
        [
            "(kludge: index: upgrading in the background (0 repos left) - results may be \
             partial until it ends)",
            "main",
            "main.py"
        ]
    );
}

/// 3.12.1: a store written by another model re-embeds by itself in a
/// 6.8.0 server; a vector search's empty, failed or partial answer says
/// so (`server status`), and stops saying it once it is done.
#[test]
fn a_reembed_in_progress_says_how_far_it_is() {
    let (mut k, f) = fake();
    settle(&mut k, &[2], "", |k| !loading(k, &[2]));
    *f.status.lock().unwrap() = STATUS_REEMBEDDING;
    let rows = searched(&mut k, &[2, 1], "mismatch");
    let t = texts(&rows);
    assert_eq!(t.len(), 2, "{t:?}");
    assert!(t[0].starts_with("(notes search --related: sqlite search: "));
    assert_eq!(
        t[1],
        "(re-embedding notes/items for nomic-embed-text: 19% (77/404)… results may be \
         partial until it ends   Enter: check embeddings)"
    );
    // While it runs every vector search asks again: a full answer is
    // partial too.
    let t = texts(&searched(&mut k, &[2, 1], "debugger"));
    assert!(t[0].starts_with("(re-embedding notes/items"), "{t:?}");
    assert!(!t[1].starts_with('('));
    // The code table is not the one being re-embedded: nothing said.
    let t = texts(&searched(&mut k, &[0, 0], "fib"));
    assert!(!t[0].starts_with('('), "{t:?}");
    // Done: the next search says nothing more, and asks no more.
    *f.status.lock().unwrap() = STATUS_REEMBEDDED;
    let t = texts(&searched(&mut k, &[2, 1], "fib"));
    assert!(!t[0].starts_with('('), "{t:?}");
    let asked = calls_of(&f, ["server", "status"]).len();
    let t = texts(&searched(&mut k, &[2, 1], "main"));
    assert!(!t[0].starts_with('('), "{t:?}");
    assert_eq!(calls_of(&f, ["server", "status"]).len(), asked);
    // Ask Kludge… says it under the group it is about.
    *f.status.lock().unwrap() = STATUS_REEMBEDDING;
    let ask = [k.ask_child().unwrap()];
    let t = texts(&searched(&mut k, &ask, "mismatch"));
    assert!(
        t.iter()
            .any(|r| r.starts_with("(Notes: re-embedding notes/items for nomic-embed-text: 19%")),
        "{t:?}"
    );
}

/// 3.12.1: no server to re-embed: an empty or failed vector search
/// asks `embeddings check` (once a minute) and says what it found of
/// the table, with Kludge's fix.
#[test]
fn an_empty_vector_search_says_what_the_embeddings_check_found() {
    let (mut k, f) = fake();
    settle(&mut k, &[2], "", |k| !loading(k, &[2]));
    *f.check.lock().unwrap() = CheckMode::Mismatch;
    let t = texts(&searched(&mut k, &[2, 1], "mismatch"));
    assert_eq!(
        t[1],
        "(embeddings check: notes/items written by ollama nomic-embed-text at 768-dim, the \
         active model makes 2048; start or restart the server (kludge server restart): it \
         re-embeds them by itself - kludge server status shows the progress   Enter: check \
         embeddings)"
    );
    // An empty code answer: the code table's line, from the same check.
    let t = texts(&searched(&mut k, &[0, 0], "zzzz"));
    assert!(
        t[0].starts_with("(embeddings check: coder/index/chunks written by "),
        "{t:?}"
    );
    assert_eq!(calls_of(&f, ["embeddings", "check"]).len(), 1, "reused");
    // All ok: nothing more than Kludge's own words.
    let (mut k, f) = fake();
    settle(&mut k, &[2], "", |k| !loading(k, &[2]));
    *f.check.lock().unwrap() = CheckMode::Ok;
    let t = texts(&searched(&mut k, &[2, 1], "zzzz"));
    assert_eq!(t, ["(no hits   Enter: check embeddings)"]);
    // A full answer needs no check.
    let (mut k, f) = fake();
    settle(&mut k, &[2], "", |k| !loading(k, &[2]));
    *f.check.lock().unwrap() = CheckMode::Mismatch;
    searched(&mut k, &[2, 1], "debugger");
    assert!(calls_of(&f, ["embeddings", "check"]).is_empty());
}

/// 3.12.1: the Check embeddings view reads `--json` into rows; exit 1
/// with a verdict is the answer, not a failure; a Kludge without
/// `--json` shows its text.
#[test]
fn check_embeddings_shows_the_embedder_each_table_the_verdict_and_the_fix() {
    let (mut k, f) = fake();
    let run = |k: &mut KludgeSource| {
        let id = k.start_run(k.check, &waker()).unwrap();
        let d = finished(k, id);
        assert_eq!(d.title, "kludge embeddings check");
        (body_text(&d.body), k.take_status())
    };
    *f.check.lock().unwrap() = CheckMode::Mismatch;
    let (body, status) = run(&mut k);
    assert_eq!(
        body,
        "embedder  ollama llama3.2:1b (2048-dim), probe ok in 67 ms\n\
         MISMATCH  coder/index/chunks  2 rows  768-dim  nomic-embed-text: written by ollama \
         nomic-embed-text at 768-dim, the active model makes 2048\n\
         MISMATCH  notes/items  3 rows  768-dim  nomic-embed-text: written by ollama \
         nomic-embed-text at 768-dim, the active model makes 2048\n\
         verdict   MISMATCH: coder/index/chunks, notes/items written by another model\n\
         fix       start or restart the server (kludge server restart): it re-embeds them by \
         itself - kludge server status shows the progress\n"
    );
    assert_eq!(
        status.as_deref(),
        Some(
            "kludge embeddings check: MISMATCH · ollama llama3.2:1b (2048-dim) · mismatched: \
             coder/index/chunks, notes/items"
        )
    );
    // The server already re-embedding: its progress, and no fix to do.
    *f.status.lock().unwrap() = STATUS_REEMBEDDING;
    let (body, _) = run(&mut k);
    assert!(body.contains(
        "\nserver    re-embedding notes/items for nomic-embed-text: 19% (77/404)…; code index: \
         re-embedding (1/1) (fakeproj)…\n\
         fix       none needed: the server re-embeds by itself; check again when it ends\n"
    ));
    *f.status.lock().unwrap() = STATUS_NOT_RUNNING;
    // A failed probe (the bundled model missing).
    *f.check.lock().unwrap() = CheckMode::Failed;
    let (body, status) = run(&mut k);
    let lines: Vec<&str> = body.lines().collect();
    assert!(lines[0].starts_with(
        "embedder  bundled bge-small-en-v1.5 (dim unknown), probe FAILED: bundled embedder init: \
         missing "
    ));
    assert_eq!(lines[3], "verdict   FAILED: the probe embed failed");
    assert_eq!(
        lines[4],
        "fix       kludge fetch-models (a running server picks the files up on its next search)"
    );
    assert!(
        status
            .unwrap()
            .contains("FAILED · bundled bge-small-en-v1.5 (dim unknown)")
    );
    // A table from before 6.8.0: its model unknown, assumed by dimension.
    *f.check.lock().unwrap() = CheckMode::Assumed;
    let (body, _) = run(&mut k);
    assert!(body.contains(
        "\nok        coder/index/chunks  12 rows  384-dim  model unknown (no record of its \
         model; same dimension, assumed)\n"
    ));
    assert!(body.contains(
        "\nMISMATCH  notes/items  3 rows  768-dim  model unknown: written by an unknown model \
         at 768-dim, the active model makes 384\n"
    ));
    // All ok.
    *f.check.lock().unwrap() = CheckMode::Ok;
    let (body, status) = run(&mut k);
    assert!(body.ends_with("\nverdict   ok\n"), "{body}");
    assert!(
        status
            .unwrap()
            .ends_with("ok · ollama nomic-embed-text (768-dim) · 2 vector tables")
    );
    // No `--json`: asked again for the text, shown as Kludge wrote it.
    *f.check.lock().unwrap() = CheckMode::Text;
    let before = calls_of(&f, ["embeddings", "check"]).len();
    let (body, status) = run(&mut k);
    assert_eq!(body, CHECK_MISMATCH_TEXT);
    let calls = calls_of(&f, ["embeddings", "check"]);
    assert_eq!(calls.len(), before + 2);
    assert_eq!(calls.last().unwrap(), &["embeddings", "check"]);
    assert!(
        status
            .unwrap()
            .starts_with("kludge embeddings check: MISMATCH - tables written by another model")
    );
}

#[test]
fn a_kg_verb_run_on_enter_shows_its_stderr_dim() {
    let (mut k, f) = fake();
    let level = [0, 4]; // Neighbourhood
    let rows = searched(&mut k, &level, "nothing");
    assert_eq!(texts(&rows), ["kludge kg neighbourhood nothing"]);
    assert!(
        calls_of(&f, ["kg", "neighbourhood"]).is_empty(),
        "only on Enter"
    );
    let Action::Detail(id) = k.activate(&rows[0]) else {
        panic!()
    };
    k.open_detail(id, &waker());
    let t = Instant::now();
    while k.detail(id).unwrap().body == Body::Loading && t.elapsed() < Duration::from_secs(2) {
        k.visit(&level, "nothing", &waker());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        body_text(&k.detail(id).unwrap().body),
        "-- 0 left out, per repo: none  (~0 tokens of 2000)\n\
         [\nkludge: nothing found - index a root first (kludge kg index)\n]"
    );
    assert_eq!(calls_of(&f, ["kg", "neighbourhood"])[0][2], "nothing");
}

#[test]
fn ask_kludge_runs_code_and_note_searches_side_by_side_and_merges_them() {
    let (mut k, f) = fake();
    // A Kludge without `ask`: the searches alone.
    f.old_ask.store(true, Ordering::Relaxed);
    let ask = [k.ask_child().unwrap()];
    assert_eq!(ask, [1]);
    assert_eq!(k.crumbs(&ask), ["Code", "Ask"]);
    assert_eq!(
        texts(&k.rows_at(&ask, 0, "")),
        ["(type a question: notes and code as you type, Enter on Ask: for an answer)"]
    );
    let rows = searched(&mut k, &ask, "main");
    // One call each, on the typed text.
    assert_eq!(calls_of(&f, ["kg", "search"])[0][2], "main");
    let notes = calls_of(&f, ["notes", "search"]);
    assert_eq!(notes.len(), 2);
    assert!(notes.iter().all(|c| c[2] == "main"));
    assert_eq!(
        texts(&rows),
        [
            "main",
            "main.py",
            "repo: python",
            "# Rust — codelldb",
            "Test",
            "(Ask: needs a newer Kludge (update Kludge))"
        ]
    );
    let t = tags(&rows);
    assert_eq!(t[0], "Code · function 0.62");
    assert!(t[1].starts_with("Code · chunk "), "{t:?}");
    // Found by both searches: once, tagged so.
    assert_eq!(t[2], "Notes · related 0.62 · text");
    assert_eq!(t[3], "Notes · related 0.58 · text");
    assert_eq!(t[4], "Notes · related 0.41");
    // Enter shows a hit as anywhere else.
    assert!(matches!(k.activate(&rows[0]), Action::Detail(_)));
    assert!(matches!(k.activate(&rows[2]), Action::Detail(_)));
    // Each part says why it is empty or what it fell back to, under its
    // group's name: 6.8.0's code search gives its text hits, the related
    // search fails.
    let rows = searched(&mut k, &ask, "down");
    let t = texts(&rows);
    assert!(t[0].starts_with("(Code: kludge: vectors unavailable: error sending request"));
    assert!(t[0].ends_with("; text matches only   Enter: check embeddings)"));
    assert_eq!(&t[1..3], ["main", "main.py"]);
    assert!(t[3].starts_with("(Notes: notes search --related: embed: error"));
    // 6.6.0's code search failed instead.
    let t = texts(&searched(&mut k, &ask, "down66"));
    assert!(t[0].starts_with("(Code: kludge: search failed: error sending request"));
    assert!(t[0].ends_with("Enter: check embeddings)"));
}

#[test]
fn the_ask_row_runs_kludge_ask_on_stdin_and_its_sources_become_rows() {
    let (mut k, f) = fake();
    *f.roots.lock().unwrap() = ASK_ROOTS;
    let ask = [k.ask_child().unwrap()];
    let rows = searched(&mut k, &ask, "how is fib done");
    assert_eq!(texts(&rows)[0], "Ask: how is fib done", "on top");
    assert_eq!(k.keys(&rows[0]), ["Enter ask"]);
    assert!(calls_of(&f, ["ask", "-"]).is_empty(), "only on Enter");
    let Action::Kludge(Op::Run(n)) = k.activate(&rows[0]) else {
        panic!("Enter asks")
    };
    let id = k.start_run(n, &waker()).unwrap();
    let d = finished(&mut k, id);
    assert_eq!(d.title, "Ask: how is fib done");
    // The question went on stdin, never on the command line.
    let call = calls_of(&f, ["ask", "-"]);
    assert_eq!(call[0][..3], ["ask", "-", "--json"]);
    assert!(!call[0].iter().any(|a| a.contains("fib")));
    let inputs = f.inputs.lock().unwrap().clone();
    assert_eq!(inputs.last().unwrap().1, "how is fib done");
    assert_eq!(
        body_text(&d.body),
        "The fibonacci helper adds the two numbers before it [1][5].\n\n\
         GET /ping answers pong [7].\n\
         [\nsources (note 2, code 3, http 1; Esc: open them under the Ask: row)\n]\
         [  note  Ping endpoint\n]\
         [  note  Fibonacci notes\n]\
         [  code  fakeproj:main.py:8-9  ping  0.66\n]\
         [  code  fakeproj:settings_fake.py:4-4  0.59\n]\
         [  code  fakeproj:main.py:1-5  fibonacci  0.43\n]\
         [  http  GET http://127.0.0.1:18080/ping  #1793849043217181\n]"
    );
    assert_eq!(
        k.take_status().as_deref(),
        Some("Ask: answered by echo · sources note 2, code 3, http 1 · 0.0 s")
    );
    // The sources, under the Ask row, to open: the score for code only.
    let rows = k.rows_at(&ask, 0, "how is fib done");
    assert_eq!(
        texts(&rows)[..7],
        [
            "Ask: how is fib done",
            "Ping endpoint",
            "Fibonacci notes",
            "fakeproj:main.py:8-9  ping",
            "fakeproj:settings_fake.py:4-4",
            "fakeproj:main.py:1-5  fibonacci",
            "GET http://127.0.0.1:18080/ping  #1793849043217181",
        ]
    );
    let t = tags(&rows);
    assert_eq!(
        t[1..7],
        [
            "Source · note",
            "Source · note",
            "Source · code 0.66",
            "Source · code 0.59",
            "Source · code 0.43",
            "Source · http"
        ]
    );
    let node = |r: &Row| match r {
        Row::Node { id, .. } => *id,
        _ => unreachable!(),
    };
    // A note opens by its title; code as a code hit (its lines, then the
    // file at its line in Kludge); HTTP its history entry.
    assert!(matches!(k.activate(&rows[1]), Action::Detail(_)));
    k.open_detail(node(&rows[1]), &waker());
    assert_eq!(called(&f, ["notes", "show"])[2], "Ping endpoint");
    assert_eq!(k.keys(&rows[3])[0], "Enter source");
    k.open_detail(node(&rows[3]), &waker());
    assert_eq!(called(&f, ["kg", "show"])[2], "fakeproj:main.py#ping");
    assert_eq!(
        k.ctrl_enter(node(&rows[3])),
        Some(Op::Pick {
            argv: vec![
                k.bin.to_string_lossy().into_owned(),
                "/tmp/pluck-scratch/code/fakeproj/main.py:8".into()
            ],
            root: Some("/tmp/pluck-scratch/code/fakeproj".into())
        })
    );
    // No symbol: its place, and Ctrl+Enter opens it.
    let d = k.detail(node(&rows[4])).unwrap();
    assert_eq!(
        body_text(&d.body),
        "fakeproj:settings_fake.py:4\n\nCtrl+Enter opens it in Kludge."
    );
    assert!(k.ctrl_enter(node(&rows[4])).is_some());
    assert_eq!(k.keys(&rows[6]), ["Enter the history entry"]);
    k.open_detail(node(&rows[6]), &waker());
    assert_eq!(
        called(&f, ["http", "history"]),
        ["http", "history", "show", "1793849043217181"]
    );
    // Enter again shows the answer; Ctrl+Enter asks again.
    assert_eq!(k.activate(&rows[0]), Action::Kludge(Op::LastRun(n)));
    let a = node(&rows[0]);
    assert_eq!(k.ctrl_enter(a), Some(Op::Run(n)));
    assert_eq!(k.ctrl_o(a), Some(Op::LastRun(n)));
    assert_eq!(
        k.keys(&rows[0]),
        [
            "Enter the answer",
            "Ctrl+Enter ask again",
            "Ctrl+c copy answer"
        ]
        .map(|s| s.replace("Ctrl+", MOD_LABEL))
    );
    assert_eq!(
        k.detail_keys(id),
        ["Ctrl+c copy answer", "Ctrl+Enter ask again"].map(|s| s.replace("Ctrl+", MOD_LABEL))
    );
    // Ask Kudge… with nothing typed: the last answer, to read again.
    let empty = k.rows_at(&ask, 0, "");
    assert_eq!(texts(&empty)[1], "Last answer: how is fib done");
    assert_eq!(k.activate(&empty[1]), Action::Kludge(Op::LastRun(n)));
    // Without a known root a code source is still shown, never opened as
    // a file: with a symbol `kg show`, else a line that says so.
    let roots: Vec<String> = Vec::new();
    let src = |r: &str| parse::AskSource {
        kind: "code".into(),
        reference: r.into(),
        score: Some(0.5),
        root: None,
    };
    let item = |r: &str| parse::ask_source(&src(r), &roots).row.item;
    assert_eq!(
        item("fakeproj:main.py:1-5  fibonacci"),
        Item::Run {
            verb: RunVerb::Show,
            arg: "fakeproj:main.py#fibonacci".into()
        }
    );
    assert!(matches!(
        item("fakeproj:settings_fake.py:4-4"),
        Item::AskSource { .. }
    ));
}

#[test]
fn an_ask_says_why_it_failed_and_shows_kludges_notes_dim() {
    let (mut k, f) = fake();
    let ask = [k.ask_child().unwrap()];
    let run = |k: &mut KludgeSource, q: &str| {
        let rows = searched(k, &ask, q);
        let Action::Kludge(Op::Run(n)) = k.activate(&rows[0]) else {
            panic!("Enter asks")
        };
        let id = k.start_run(n, &waker()).unwrap();
        (finished(k, id), id)
    };
    // No agent: Kludge's message and what to set, once (not its stderr
    // line again); the footer says it too.
    let (d, id) = run(&mut k, "no agent");
    let t = body_text(&d.body);
    assert_eq!(
        t,
        "\nKludge could not answer: no agent configured: set [search] ask_agent or add \
         an [[agents]] entry (kludge config edit)\n"
    );
    assert!(
        matches!(&d.body, Body::Rich { run: Some(RunState::Done(e)), .. } if e.starts_with("exit 1"))
    );
    assert!(
        k.take_status()
            .unwrap()
            .starts_with("Ask: no agent configured: set [search] ask_agent")
    );
    assert_eq!(
        k.copy_answer(k.node_index(id).unwrap()),
        "no answer to copy yet"
    );
    assert_eq!(k.detail_keys(id), [format!("{MOD_LABEL}Enter ask again")]);
    // Nothing matched: Kludge's notes dim, the answer anyway.
    let (d, _) = run(&mut k, "nothing");
    assert_eq!(
        body_text(&d.body),
        "[ask: code and notes unavailable: error sending request for url \
         (http://127.0.0.1:1/api/embeddings)\n][ask: nothing in the store matched; \
         answering without context\n][\nsources: none\n]"
    );
    // The embedder down: the text-only note above the answer.
    let (d, _) = run(&mut k, "fallback");
    assert!(
        body_text(&d.body).starts_with(
            "[vectors unavailable: error sending request for url \
             (http://127.0.0.1:1/api/embeddings); text matches only\n]The fibonacci"
        ),
        "{}",
        body_text(&d.body)
    );
    // Ctrl+k stops it; Esc (closing the view) leaves it running.
    let rows = searched(&mut k, &ask, "hold on");
    let Action::Kludge(Op::Run(n)) = k.activate(&rows[0]) else {
        panic!("Enter asks")
    };
    let id = k.start_run(n, &waker()).unwrap();
    assert!(k.running(id));
    assert_eq!(
        k.detail_keys(id),
        ["Ctrl+k stop", "Esc leave it running"].map(|s| s.replace("Ctrl+", MOD_LABEL)),
        "nothing to copy yet"
    );
    k.close_detail(id);
    assert!(k.running(id), "Esc leaves it running");
    assert!(k.stop(id));
    let d = finished(&mut k, id);
    assert!(
        matches!(&d.body, Body::Rich { run: Some(RunState::Done(e)), .. } if e.starts_with("stopped"))
    );
    assert_eq!(calls_of(&f, ["ask", "-"]).len(), 4);
    // An older Kludge: no Ask row, a dim line at the bottom.
    let (mut k, f) = fake();
    f.old_ask.store(true, Ordering::Relaxed);
    let t = texts(&searched(&mut k, &ask, "main"));
    assert_eq!(
        t.last().unwrap(),
        "(Ask: needs a newer Kludge (update Kludge))"
    );
    assert!(!t.iter().any(|r| r.starts_with("Ask: main")));
}

// ───────── 3.14.3: Kludge 6.12.0 ─────────

/// The fake secrets the 6.12.0 history fixtures hold (revealed only).
pub(crate) const FAKE_612_SECRETS: [&str; 7] = [
    "fake-token-123",
    "fake-cookie-222",
    "fake-body-pass-333",
    "fake-resp-token-456",
    "fake-pass-789",
    "fake-session-abc",
    "fake-resp-key-321",
];

/// Ask `q` on Ask Kludge… and wait for the answer; the rows after.
pub(crate) fn asked(k: &mut KludgeSource, q: &str) -> Vec<Row> {
    let ask = [k.ask_child().unwrap()];
    let rows = searched(k, &ask, q);
    let Action::Kludge(Op::Run(n)) = k.activate(&rows[0]) else {
        panic!("Enter asks")
    };
    let id = k.start_run(n, &waker()).unwrap();
    finished(k, id);
    k.rows_at(&ask, 0, q)
}

/// The row whose text is `text`.
pub(crate) fn row_named<'a>(rows: &'a [Row], text: &str) -> &'a Row {
    rows.iter()
        .find(|r| texts(std::slice::from_ref(r))[0] == text)
        .unwrap_or_else(|| panic!("no row {text:?} in {:?}", texts(rows)))
}

#[test]
fn a_6_12_history_entry_shows_kludges_masks_and_ctrl_e_fetches_it_revealed() {
    let (mut k, f) = fake();
    *f.v612.lock().unwrap() = Some(DRY_612);
    let rows = asked(&mut k, "what does ping answer");
    let http = row_named(&rows, "GET http://127.0.0.1:18081/ping  #1793855605773628");
    let id = id_of(http);
    k.open_detail(id, &waker());
    let d = loaded(&mut k, id);
    assert_eq!(
        called(&f, ["http", "history"]),
        ["http", "history", "show", "1793855605773628"]
    );
    // Kludge's masks drawn hidden, `masked by Kludge` dim below; the
    // stderr line is a note, not an error, and not shown again.
    assert!(d.body.has_secret());
    let looks = shown(&d);
    assert!(
        looks.contains("Authorization: Bearer ••••••••\n"),
        "{looks}"
    );
    assert!(looks.contains("\"password\": \"••••••••\""), "{looks}");
    assert!(looks.ends_with("\nmasked by Kludge\n"));
    assert!(!looks.contains("secret values masked"));
    assert!(
        !FAKE_612_SECRETS.iter().any(|s| looks.contains(s)),
        "{looks}"
    );
    // Every secret span is Kludge's mask: Pluck hid nothing of its own.
    assert!(
        spans(&d)
            .iter()
            .filter(|s| s.secret)
            .all(|s| s.text == KLUDGE_MASK)
    );
    assert_eq!(spans(&d).iter().filter(|s| s.secret).count(), 7);
    // Ctrl+e: `--reveal`, the title says so.
    assert!(k.can_reveal(id));
    k.reveal(id, true, &waker());
    let d = loaded(&mut k, id);
    assert_eq!(
        d.title,
        "GET http://127.0.0.1:18081/ping  #1793855605773628 (revealed)"
    );
    assert_eq!(
        called(&f, ["http", "history"]),
        ["http", "history", "show", "1793855605773628", "--reveal"]
    );
    assert!(body_text(&d.body).contains("Authorization: Bearer fake-token-123\n"));
    // Ctrl+c copies the revealed entry (through the copy history skips).
    assert_eq!(
        k.reveal_args(id),
        Some((
            args(&["http", "history", "show", "1793855605773628", "--reveal"]),
            "history entry"
        ))
    );
    // Ctrl+e again, or leaving: masked again, the revealed text gone.
    k.reveal(id, false, &waker());
    assert!(shown(&k.detail(id).unwrap()).contains("Bearer ••••••••"));
    k.reveal(id, true, &waker());
    loaded(&mut k, id);
    k.close_detail(id);
    assert!(!k.details.contains_key(&(REVEAL_ID | id)));
    let text = body_text(&k.detail(id).unwrap().body);
    assert!(!FAKE_612_SECRETS.iter().any(|s| text.contains(s)));
}

#[test]
fn an_older_kludges_history_entry_is_still_masked_by_pluck() {
    // 6.10.0: no dry run, the entry as it came; Pluck hides what looks
    // secret and the panel reveals it (nothing to fetch).
    let (mut k, f) = fake();
    let rows = asked(&mut k, "what does ping answer");
    let http = row_named(&rows, "GET http://127.0.0.1:18080/ping  #1793849043217181");
    let id = id_of(http);
    k.open_detail(id, &waker());
    let d = loaded(&mut k, id);
    let looks = shown(&d);
    assert!(!looks.contains("fake-token-123") && !looks.contains("fake-pass-789"));
    assert!(!looks.contains("masked by Kludge"));
    assert!(
        body_text(&d.body).contains("Bearer fake-token-123"),
        "the real text"
    );
    assert!(!k.can_reveal(id), "the panel reveals its spans");
    assert_eq!(k.reveal_args(id).map(|a| a.1), Some("history entry"));
    assert!(calls_of(&f, ["ask", "--dry-run"]).len() == 1);
    assert!(
        calls_of(&f, ["ask", "--help"]).len() == 1,
        "asked as before"
    );
    // 6.12.0 when the entry has nothing secret: no stderr line, and
    // nothing hidden by Pluck either.
    let o = Output {
        text: "GET http://h/x\nx-api-key: abc\n".into(),
        truncated: false,
        stderr: String::new(),
    };
    let (spans, _, masked) = history_view(o.clone(), true);
    assert!(!masked && spans.iter().all(|s| !s.secret));
    let (spans, _, masked) = history_view(o, false);
    assert!(!masked && spans.iter().any(|s| s.secret && s.text == "abc"));
}

#[test]
fn a_6_12_code_source_opens_by_its_own_root_with_no_kg_roots_call() {
    let (mut k, f) = fake();
    *f.v612.lock().unwrap() = Some(DRY_612);
    let rows = asked(&mut k, "how is fib done");
    assert!(calls_of(&f, ["kg", "roots"]).is_empty(), "no kg roots");
    let code = row_named(&rows, "fakeproj:main.py:1-5  fibonacci");
    assert_eq!(
        k.ctrl_enter(id_of(code)),
        Some(Op::Pick {
            argv: vec![
                k.bin.to_string_lossy().into_owned(),
                "/tmp/pluck-scratch/code/fakeproj/main.py:1".into()
            ],
            root: Some("/tmp/pluck-scratch/code/fakeproj".into())
        })
    );
    // 6.10.0's sources (no root): `kg roots` as before.
    let (mut k, f) = fake();
    *f.roots.lock().unwrap() = ASK_ROOTS;
    asked(&mut k, "how is fib done");
    assert_eq!(calls_of(&f, ["kg", "roots"]).len(), 1);
}

#[test]
fn the_ask_rows_hint_names_the_agent_or_says_there_is_none() {
    let hint = |dry: Option<(&'static str, &'static str)>| {
        let (mut k, f) = fake();
        *f.v612.lock().unwrap() = dry;
        let ask = [k.ask_child().unwrap()];
        searched(&mut k, &ask, "fib");
        let t = Instant::now();
        while k.ask_verb.is_none() && t.elapsed() < Duration::from_secs(2) {
            k.receive();
            std::thread::sleep(Duration::from_millis(5));
        }
        let rows = k.rows_at(&ask, 0, "fib");
        // The dry run once, never a real ask (Enter alone asks).
        assert!(calls_of(&f, ["ask", "-"]).is_empty());
        assert_eq!(calls_of(&f, ["ask", "--dry-run"]).len(), 1);
        (hint_of(&rows[0]), k.masks_history)
    };
    assert_eq!(
        hint(Some(DRY_612)),
        (
            "Enter: ask echo from your notes, code and HTTP history".into(),
            true
        )
    );
    assert_eq!(
        hint(Some(DRY_612_NO_AGENT)),
        (
            "no agent configured: set [search] ask_agent (kludge config edit)".into(),
            true
        )
    );
    assert_eq!(
        hint(Some(DRY_612_MISSING)),
        (
            "no agent `x` in [[agents]] ([search] ask_agent)".into(),
            true
        )
    );
    // 6.10.0 refuses the flag: the hint as before, Pluck masks history.
    assert_eq!(
        hint(None),
        (
            "Enter: Kludge's agent answers from your notes, code and HTTP history".into(),
            false
        )
    );
    // Asked again only once a minute: more typing asks no more.
    let (mut k, f) = fake();
    *f.v612.lock().unwrap() = Some(DRY_612);
    let ask = [k.ask_child().unwrap()];
    searched(&mut k, &ask, "fib");
    searched(&mut k, &ask, "fibonacci");
    assert_eq!(calls_of(&f, ["ask", "--dry-run"]).len(), 1);
}

#[test]
fn the_top_level_search_asks_kludge_below_the_menu_rows_it_matches() {
    let (mut k, f) = fake();
    settle(&mut k, &[], "", |k| k.active.is_some());
    let rows = searched(&mut k, &[], "help");
    let t = texts(&rows);
    assert_eq!(t[0], "Help", "the menu row first");
    assert!(t.contains(&"main".to_string()), "then the code hits: {t:?}");
    assert_eq!(calls_of(&f, ["kg", "search"])[0][2], "help");
    // Nothing typed: no search.
    let before = f.calls.lock().unwrap().len();
    settle(&mut k, &[], "", |_| false);
    assert!(
        !f.calls.lock().unwrap()[before..]
            .iter()
            .any(|c| c.len() >= 2 && c[..2] == ["kg", "search"])
    );
    // The root's row opens Ask Kludge… (the panel moves there).
    let root = k.rows(0, "anything");
    assert_eq!(texts(&root)[0], "Ask");
    assert_eq!(k.activate(&root[0]), Action::Kludge(Op::Ask));
}

// ───────── 3.11.1: no silent empties, Check Kludge ─────────

/// A `kludge` that answers every call with `text` (exit 0).
struct Says(String);

impl Runner for Says {
    fn run(
        &self,
        _args: &[String],
        _timeout: Duration,
        _cancel: Option<&AtomicBool>,
    ) -> (Option<i32>, Result<Output, Failure>) {
        (
            Some(0),
            Ok(Output {
                text: self.0.clone(),
                truncated: false,
                stderr: String::new(),
            }),
        )
    }
}

#[test]
fn an_answer_pluck_cannot_read_says_so_and_a_failure_its_exit_code() {
    // Another Kludge's shape: the level says it could not read it.
    let mut k = KludgeSource::with_runner(
        Arc::new(Says(r#"{"items": []}"#.into())),
        PathBuf::from("/x/kludge"),
    );
    k.debounce_scale = 0.1;
    // HTTP's Collections (3.18.0: its own tree) as Kludge's levels.
    let mut h = crate::sources::http::with_runner(
        Arc::new(Says(r#"{"items": []}"#.into())),
        PathBuf::from("/x/kludge"),
    );
    for (http, path) in [
        (true, vec![1]),
        (false, vec![2]),
        (false, vec![0, 6]),
        (false, vec![5]),
    ] {
        let k = if http { &mut h } else { &mut k };
        settle(k, &path, "", |k| !loading(k, &path));
        let t = texts(&k.rows_at(&path, 0, ""));
        assert_eq!(t.len(), 1, "{path:?}: {t:?}");
        assert!(
            t[0].starts_with("(couldn't read Kludge's answer ("),
            "{path:?}: {t:?}"
        );
    }
    let t = texts(&searched(&mut k, &[0, 0], "x"));
    assert!(
        t[0].starts_with("(couldn't read Kludge's answer (kg search: "),
        "{t:?}"
    );
    // A call that failed: its first line and its exit code.
    let (mut k, _) = fake();
    settle(&mut k, &[4, 0], "", |k| !loading(k, &[4, 0]));
    let t = texts(&k.rows_at(&[4, 0], 0, ""));
    assert!(t[0].ends_with("(exit 1))"), "{t:?}");
}

#[test]
fn a_kludge_that_cannot_start_says_so_in_every_search() {
    let mut k = KludgeSource::with_runner(
        Arc::new(Bin(PathBuf::from("/nonexistent/kludge"))),
        PathBuf::from("/nonexistent/kludge"),
    );
    k.debounce_scale = 0.1;
    for path in [[0, 0], [0, 1]] {
        let t = texts(&searched(&mut k, &path, "fib"));
        assert!(t[0].starts_with("(kludge: "), "{path:?}: {t:?}");
    }
    let t = texts(&searched(&mut k, &[1], "fib"));
    assert!(t[0].starts_with("(Code: kludge: "), "{t:?}");
    assert!(t[1].starts_with("(Notes: kludge: "), "{t:?}");
}

#[test]
fn check_kludge_reports_each_call_through_the_panels_runner() {
    let (mut k, f) = fake();
    let rows = k.rows_at(&[], 0, "");
    let Action::Detail(id) = k.activate(&rows[6]) else {
        panic!("Enter shows the report")
    };
    k.open_detail(id, &waker());
    let t = Instant::now();
    while k.detail(id).unwrap().body == Body::Loading && t.elapsed() < Duration::from_secs(2) {
        k.receive();
        std::thread::sleep(Duration::from_millis(5));
    }
    let Body::Text { text, .. } = k.detail(id).unwrap().body else {
        panic!()
    };
    for argv in [
        "$ kludge --version",
        "$ kludge kg roots --json",
        "$ kludge kg search test --k 20 --json",
        "$ kludge notes ls -n 0 --json",
        "$ kludge http ls --json",
    ] {
        assert!(
            text.contains(&format!("{argv}\n  exit 0 in ")),
            "{argv}: {text}"
        );
    }
    assert!(text.contains("  kludge: /x/kludge\n"));
    assert!(
        text.contains("Pluck reads it: yes (1 rows at the top)"),
        "kg roots"
    );
    // A code search's and the notes' text never; their size only.
    assert!(
        !text.contains("fibonacci") && !text.contains("codelldb"),
        "{text}"
    );
    assert!(text.contains("(URL queries cut)"));
    assert!(calls(&f).iter().any(|c| c[..] == ["--version"]));
    // Closing it drops it: Enter runs it again.
    k.close_detail(id);
    assert!(k.detail(id).unwrap().body == Body::Loading);
}

/// 3.14.0: Kludge 6.11.0. `server status --json` (the text from an older
/// Kludge), the check's `reembedding` verdict as healthy and in progress,
/// a vector search's fallback rows tagged `text` in place of a score.
#[test]
fn kludge_6_11_status_json_a_reembedding_check_and_text_fallback_rows() {
    let (mut k, f) = fake();
    // The server re-embeds: the related search's row follows its JSON.
    *f.status.lock().unwrap() = STATUS_611_REEMBEDDING;
    *f.check.lock().unwrap() = CheckMode::Reembedding;
    settle(&mut k, &[2], "", |k| !loading(k, &[2]));
    let t = texts(&searched(&mut k, &[2, 1], "fallback611"));
    assert!(
        t.iter().any(|r| r
            == "(re-embedding notes/items for llama3.2:1b: 37% (153/403)… results may be partial \
                until it ends   Enter: check embeddings)"),
        "{t:?}"
    );
    assert!(calls_of(&f, ["server", "status"])[0].ends_with(&["--json".to_string()]));
    // Its rows are text matches: `text`, not a score of 0.
    let rows = searched(&mut k, &[2, 1], "fallback611");
    let hit = rows
        .iter()
        .find(|r| texts(std::slice::from_ref(r))[0] == "Fake note 1")
        .unwrap();
    assert!(hint_of(hit).ends_with("text"), "{}", hint_of(hit));
    // In Ask Kludge… the tag says it.
    let ask = [k.ask_child().unwrap()];
    let rows = searched(&mut k, &ask, "fallback611");
    let tg = tags(&rows);
    assert!(tg.contains(&"Code · function text".to_string()), "{tg:?}");
    assert!(tg.contains(&"Notes · text".to_string()), "{tg:?}");
    assert!(!tg.iter().any(|t| t.contains("related")), "{tg:?}");
    // The check view: re-embedding, no fix needed, never MISMATCH.
    let id = k.start_run(k.check, &waker()).unwrap();
    let d = finished(&mut k, id);
    let body = body_text(&d.body);
    assert!(
        body.contains("verdict   re-embedding by the server: coder/index/chunks 49% (153/307)"),
        "{body}"
    );
    assert!(body.contains("fix       none needed"));
    assert!(!body.contains("MISMATCH"));
    // The doctor reads the JSON; with no server `{"server":null}`, exit 1.
    let report = |f: &Arc<Fake>| {
        doctor::report_with(
            Some(&**f as &dyn Runner),
            Some(Path::new("/x/kludge")),
            "in a test",
        )
    };
    let r = report(&f);
    assert!(
        r.contains("$ kludge server status --json\n  exit 0 in "),
        "{r}"
    );
    assert!(r.contains(
        "  server: running · embeddings ollama llama3.2:1b (2048-dim), remote · re-embedding \
         notes/items for llama3.2:1b: 37% (153/403)…\n"
    ));
    assert!(r.contains("  embeddings: re-embedding · ollama llama3.2:1b (2048-dim) · "));
    assert!(!r.contains("pluck-scratch"), "never the store's path");
    *f.status.lock().unwrap() = STATUS_611_OFF;
    let r = report(&f);
    assert!(
        r.contains("$ kludge server status --json\n  exit 1 in "),
        "{r}"
    );
    assert!(r.contains("  server: not running\n"));
    *f.status.lock().unwrap() = STATUS_611;
    assert!(report(&f).contains("  server: running · embeddings ollama nomic-embed-text"));
    // 6.8.0's text (it ignores `--json`): read as before.
    *f.status.lock().unwrap() = STATUS_REEMBEDDING;
    assert!(report(&f).contains("  server: running · embeddings "));
}

/// 3.14.0: the doctor's `ask` line: whether this Kludge has it (`ask
/// --help`, never a real ask) and the agent, from the file
/// `KLUDGE_CONFIG_PATH` names or `config export config`.
#[test]
fn the_doctor_says_whether_ask_is_there_and_which_agent_answers() {
    let (_, f) = fake();
    let r = doctor::ask(&*f, None);
    // 6.10.0 refuses `--dry-run`: `ask --help` and the config, as before.
    assert!(
        r.starts_with("$ kludge ask --dry-run --json\n  exit 2 in "),
        "{r}"
    );
    assert!(r.contains("\n$ kludge ask --help\n  exit 0 in "), "{r}");
    assert!(
        r.ends_with("  ask: available (agent: the chat's default; [search] ask_agent is empty)\n"),
        "{r}"
    );
    assert!(calls_of(&f, ["ask", "-"]).is_empty(), "no real ask");
    let dir = std::env::temp_dir().join(format!("pluck-ask-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("kludge.toml");
    std::fs::write(&file, "[search]\nask_agent = \"tiny\"\n").unwrap();
    let r = doctor::ask(&*f, Some(file.as_os_str()));
    assert!(r.ends_with("  ask: available (agent tiny)\n"), "{r}");
    std::fs::remove_dir_all(&dir).unwrap();
    f.old_ask.store(true, Ordering::Relaxed);
    let r = doctor::ask(&*f, None);
    assert!(r.ends_with(&format!("  ask: {NEEDS_NEWER}\n")), "{r}");
    // 6.12.0: the dry run alone, no TOML read.
    for (dry, line) in [
        (
            DRY_612,
            "  ask: available (agent echo, echo, from [search] ask_agent)\n",
        ),
        (
            DRY_612_NO_AGENT,
            "  ask: no agent configured: set [search] ask_agent or add an [[agents]] entry \
             (kludge config edit)\n",
        ),
        (
            DRY_612_MISSING,
            "  ask: no agent `x` in [[agents]] ([search] ask_agent)\n",
        ),
    ] {
        let (_, f) = fake();
        *f.v612.lock().unwrap() = Some(dry);
        let r = doctor::ask(&*f, None);
        assert!(
            r.starts_with("$ kludge ask --dry-run --json\n  exit "),
            "{r}"
        );
        assert!(r.ends_with(line), "{r}");
        assert!(calls_of(&f, ["ask", "--help"]).is_empty());
        assert!(calls_of(&f, ["config", "export"]).is_empty());
        assert!(calls_of(&f, ["ask", "-"]).is_empty(), "no real ask");
    }
}

/// 3.12.1: `pluck doctor kludge` and Check Kludge add the embeddings
/// check and the server's status, one summary line each: never the
/// probe's error, the store's path or a row.
#[test]
fn the_doctor_sums_up_the_embeddings_check_and_the_server() {
    let (_, f) = fake();
    let report = |f: &Arc<Fake>| {
        doctor::report_with(
            Some(&**f as &dyn Runner),
            Some(Path::new("/x/kludge")),
            "in a test",
        )
    };
    *f.check.lock().unwrap() = CheckMode::Mismatch;
    *f.status.lock().unwrap() = STATUS_REEMBEDDING;
    let r = report(&f);
    assert!(
        r.contains("$ kludge embeddings check --json\n  exit 1 in "),
        "{r}"
    );
    assert!(r.contains(
        "  embeddings: MISMATCH · ollama llama3.2:1b (2048-dim) · mismatched: \
         coder/index/chunks, notes/items\n"
    ));
    assert!(r.contains("$ kludge server status --json\n  exit 0 in "));
    assert!(r.contains(
        "  server: running · embeddings ollama nomic-embed-text (768-dim), remote · \
         re-embedding notes/items for nomic-embed-text: 19% (77/404)…\n"
    ));
    assert!(
        !r.contains("pluck-scratch"),
        "no path from Kludge's answers: {r}"
    );
    // A failed probe: the verdict, never its error.
    *f.check.lock().unwrap() = CheckMode::Failed;
    let r = report(&f);
    assert!(
        r.contains("  embeddings: FAILED · bundled bge-small-en-v1.5 (dim unknown) · the probe")
    );
    assert!(!r.contains("model.onnx"));
    // Without `--json`: the text's verdict line.
    *f.check.lock().unwrap() = CheckMode::Text;
    let r = report(&f);
    assert!(r.contains("$ kludge embeddings check\n  exit 1 in "), "{r}");
    assert!(r.contains("  embeddings: MISMATCH - tables written by another model: "));
    // 6.6.0: no check at all.
    *f.check.lock().unwrap() = CheckMode::None;
    *f.status.lock().unwrap() = STATUS_NOT_RUNNING;
    let r = report(&f);
    assert!(r.contains(&format!("  embeddings: {NEEDS_NEWER}\n")), "{r}");
    assert!(r.contains("  server: not running\n"));
}

/// Live (3.12.1), a SCRATCH store only (`KLUDGE_DB_PATH`, `HOME` and
/// `XDG_RUNTIME_DIR` in a scratch dir; `KLUDGE_CONFIG_PATH` picks the
/// embedder): Check embeddings, a code and a related search, Ask Kludge…
/// and the doctor against the installed Kludge, through a scratch server
/// when one runs. `PLUCK_LIVE_Q` is the query (default `fibonacci`).
/// Prints the rows Pluck shows for the notes and verdicts, never a hit's
/// text (only how many there are).
#[test]
#[ignore]
fn kludge_live_scratch_embeddings() {
    let db = std::env::var("KLUDGE_DB_PATH").expect("KLUDGE_DB_PATH: a scratch store");
    let home = std::env::var("HOME").unwrap();
    assert!(
        db.starts_with(&home) && Path::new(&home).parent() != Some(Path::new("/Users")),
        "a scratch HOME and store only"
    );
    let q = std::env::var("PLUCK_LIVE_Q").unwrap_or_else(|_| "fibonacci".into());
    let bin = detect().expect("kludge installed");
    let mut k = KludgeSource::new(bin.clone());
    settle(&mut k, &[], "", |k| k.active.is_some());
    // The Check embeddings view.
    let t = Instant::now();
    let id = k.start_run(k.check, &waker()).unwrap();
    // The probe can load a model: longer than `finished`'s 2 s.
    while k.running(id) && t.elapsed() < Duration::from_secs(60) {
        k.receive();
        std::thread::sleep(Duration::from_millis(20));
    }
    let d = finished(&mut k, id);
    eprintln!("check in {} ms:", t.elapsed().as_millis());
    for l in body_text(&d.body).lines() {
        eprintln!("  | {l}");
    }
    eprintln!("  footer: {:?}", k.take_status());
    // The searches: their dim rows, and how many hits.
    let notes = |rows: &[Row]| -> (Vec<String>, usize) {
        let t = texts(rows);
        let dim: Vec<String> = t.iter().filter(|r| r.starts_with('(')).cloned().collect();
        let n = t.len() - dim.len();
        (dim, n)
    };
    // A live search can take longer than `searched`'s 2 s.
    let searched = |k: &mut KludgeSource, path: &[usize], q: &str| {
        let t = Instant::now();
        loop {
            let rows = searched(k, path, q);
            if !texts(&rows).iter().any(|r| r.contains("searching"))
                || t.elapsed() > Duration::from_secs(30)
            {
                return rows;
            }
        }
    };
    settle(&mut k, &[2], "", |k| !loading(k, &[2]));
    for (name, path) in [("code search", vec![0, 0]), ("related", vec![2, 1])] {
        let t = Instant::now();
        let rows = searched(&mut k, &path, &q);
        let (dim, n) = notes(&rows);
        eprintln!(
            "{name} in {} ms: {n} hits; notes {dim:?}",
            t.elapsed().as_millis()
        );
        // 6.11.0: a fallback row's hint ends `text`, not a score.
        if let Some(r) = rows
            .iter()
            .find(|r| !texts(std::slice::from_ref(r))[0].starts_with('('))
        {
            let h = hint_of(r);
            eprintln!("  first hit's score: {:?}", h.rsplit("  ").next());
        }
        for r in rows
            .iter()
            .filter(|r| texts(std::slice::from_ref(r))[0].starts_with('('))
        {
            eprintln!("  keys {:?}", k.keys(r));
        }
    }
    let ask = [k.ask_child().unwrap()];
    let t = Instant::now();
    let rows = searched(&mut k, &ask, &q);
    let (dim, n) = notes(&rows);
    eprintln!(
        "ask in {} ms: {n} rows; notes {dim:?}",
        t.elapsed().as_millis()
    );
    let mut seen = Vec::new();
    for t in tags(&rows) {
        if !t.is_empty() && !seen.contains(&t) {
            seen.push(t);
        }
    }
    eprintln!("  tags: {seen:?}");
    // The doctor's two new lines.
    let r = doctor::report(Some(&bin), "in a live test");
    for l in r.lines().filter(|l| {
        l.starts_with("$ kludge embeddings")
            || l.starts_with("$ kludge server")
            || l.starts_with("  embeddings:")
            || l.starts_with("  server:")
    }) {
        eprintln!("doctor | {l}");
    }
}

/// Live (3.14.0), a SCRATCH store only (`KLUDGE_DB_PATH`, `HOME` and
/// `XDG_RUNTIME_DIR` in a scratch dir; `KLUDGE_CONFIG_PATH` names the
/// embedder and `[search] ask_agent`): the `Ask:` row of Ask Kludge…
/// against the installed Kludge, `kludge ask - --json` with the question
/// on stdin; then a stopped ask, and the doctor's line. `PLUCK_LIVE_Q` is
/// the question (default about the fake data). Prints the run's shape
/// (never the answer's text: its size), the source rows (refs of the
/// fake data), what Enter and Ctrl+Enter do on each.
#[test]
#[ignore]
fn kludge_live_scratch_ask() {
    let db = std::env::var("KLUDGE_DB_PATH").expect("KLUDGE_DB_PATH: a scratch store");
    let home = std::env::var("HOME").unwrap();
    assert!(
        db.starts_with(&home) && Path::new(&home).parent() != Some(Path::new("/Users")),
        "a scratch HOME and store only"
    );
    let q = std::env::var("PLUCK_LIVE_Q")
        .unwrap_or_else(|_| "what does the ping endpoint answer".into());
    let bin = detect().expect("kludge installed");
    let mut k = KludgeSource::new(bin.clone());
    settle(&mut k, &[], "", |k| k.active.is_some());
    let ask = [k.ask_child().unwrap()];
    let t = Instant::now();
    loop {
        let rows = searched(&mut k, &ask, &q);
        if !texts(&rows).iter().any(|r| r.contains("searching"))
            || t.elapsed() > Duration::from_secs(30)
        {
            break;
        }
    }
    // The dry run (6.12.0) lands off the UI thread: the hint follows.
    let t2 = Instant::now();
    while k.ask_verb.is_none() && t2.elapsed() < Duration::from_secs(5) {
        k.receive();
        std::thread::sleep(Duration::from_millis(5));
    }
    let rows = k.rows_at(&ask, 0, &q);
    eprintln!(
        "ask kludge… in {} ms: first row {:?}, keys {:?}, ask known: {:?}, hint {:?}, \
         Kludge masks history: {}",
        t.elapsed().as_millis(),
        texts(&rows)[0].starts_with("Ask: "),
        k.keys(&rows[0]),
        k.ask_verb,
        hint_of(&rows[0]),
        k.masks_history
    );
    let Action::Kludge(Op::Run(n)) = k.activate(&rows[0]) else {
        panic!("Enter asks: {:?}", k.activate(&rows[0]))
    };
    let t = Instant::now();
    let id = k.start_run(n, &waker()).unwrap();
    let mut first_text = None;
    while k.running(id) && t.elapsed() < Duration::from_secs(200) {
        k.receive();
        if first_text.is_none()
            && let Some(r) = k.runs.get(&k.nodes[n].item)
            && lock(&r.out)
                .ask
                .as_ref()
                .is_some_and(|a| !a.text.is_empty())
        {
            first_text = Some(t.elapsed().as_millis());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    k.receive();
    let d = k.detail(id).unwrap();
    let (chars, notes, sources) = {
        let r = k.runs.get(&k.nodes[n].item).unwrap();
        let o = lock(&r.out);
        let a = o.ask.as_ref().unwrap();
        (
            a.text.chars().count(),
            o.lines.iter().map(|(_, l)| l.clone()).collect::<Vec<_>>(),
            a.counts(),
        )
    };
    let end = match &d.body {
        Body::Rich {
            run: Some(RunState::Done(e)),
            ..
        } => e.clone(),
        _ => "running".into(),
    };
    eprintln!(
        "ask: {end}; first text at {first_text:?} ms; answer {chars} chars; sources {sources}"
    );
    eprintln!("  stderr notes (dim): {notes:?}");
    eprintln!("  footer: {:?}", k.take_status());
    eprintln!("  view keys: {:?}", k.detail_keys(id));
    // The dim tail of the view (the sources block or the failure).
    if let Body::Rich { spans, .. } = &d.body {
        for s in spans.iter().filter(|s| s.dim) {
            eprintln!("  | {}", s.text.trim_end());
        }
        if let Some(fail) = spans
            .iter()
            .find(|s| s.text.contains("Kludge could not answer"))
        {
            eprintln!("  | {}", fail.text.trim());
        }
    }
    let rows = k.rows_at(&ask, 0, &q);
    for r in rows.iter().skip(1) {
        let t = texts(std::slice::from_ref(r))[0].clone();
        let tag = tags(std::slice::from_ref(r))[0].clone();
        if !tag.starts_with("Source") {
            break;
        }
        let Row::Node { id, .. } = r else { continue };
        let item = &k.nodes[*id as usize].item;
        let history = matches!(item, Item::History { .. });
        let what = match item {
            Item::Hit {
                file, line, show, ..
            } => format!(
                "Hit file={} line={line} show={show:?}",
                file.replace(&home, "~")
            ),
            other => format!("{other:?}"),
        };
        eprintln!("  row {t:?}  [{tag}]  {what}");
        eprintln!(
            "      Enter {:?}  Ctrl+Enter {:?}",
            k.activate(r),
            k.ctrl_enter(*id)
                .map(|op| format!("{op:?}").replace(&home, "~"))
        );
        // Enter's detail: its size only.
        k.open_detail(*id, &waker());
        let t = Instant::now();
        let body = loop {
            k.receive();
            let b = k.detail(*id).map(|d| d.body);
            if !matches!(b, Some(Body::Loading)) || t.elapsed() > Duration::from_secs(10) {
                break b;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        if let Some(b) = body {
            eprintln!(
                "      detail: {} chars, secrets hidden: {}",
                body_text(&b).len(),
                b.has_secret()
            );
            // A history entry Kludge masked (6.12.0): its masks, then
            // Ctrl+e and Ctrl+c (the clipboard only in an isolated run).
            if history {
                let masks = match &b {
                    Body::Rich { spans, .. } => spans
                        .iter()
                        .filter(|s| s.secret && s.text == KLUDGE_MASK)
                        .count(),
                    _ => 0,
                };
                let hid = *id;
                eprintln!(
                    "      Kludge's masks: {masks}, Ctrl+e fetches it: {}",
                    k.can_reveal(hid)
                );
                if k.can_reveal(hid) {
                    k.reveal(hid, true, &waker());
                    let t = Instant::now();
                    let shown = loop {
                        k.receive();
                        let d = k.detail(hid).unwrap();
                        if d.body != Body::Loading || t.elapsed() > Duration::from_secs(10) {
                            break d;
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    };
                    let text = body_text(&shown.body);
                    eprintln!(
                        "      revealed: {:?}, {} chars, Kludge's mask left: {}",
                        shown.title.ends_with("(revealed)"),
                        text.len(),
                        text.contains(KLUDGE_MASK)
                    );
                    if crate::store::isolated() {
                        eprintln!("      Ctrl+c: {:?}", k.copy_detail(hid, &waker()));
                    }
                    k.close_detail(hid);
                    eprintln!(
                        "      closed: revealed text dropped: {}",
                        !k.details.contains_key(&(REVEAL_ID | hid))
                    );
                }
            }
        }
    }
    // A second question, stopped as soon as it runs.
    let rows = searched(&mut k, &ask, &format!("{q} again"));
    let Action::Kludge(Op::Run(n2)) = k.activate(&rows[0]) else {
        panic!()
    };
    let t = Instant::now();
    let id2 = k.start_run(n2, &waker()).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(k.stop(id2) || !k.running(id2));
    while k.running(id2) && t.elapsed() < Duration::from_secs(10) {
        k.receive();
        std::thread::sleep(Duration::from_millis(10));
    }
    eprintln!(
        "stopped ask: {:?} in {} ms; footer {:?}",
        k.runs.get(&k.nodes[n2].item).map(run_tag),
        t.elapsed().as_millis(),
        k.take_status()
    );
    let r = doctor::report(Some(&bin), "in a live test");
    for l in r
        .lines()
        .filter(|l| l.starts_with("$ kludge ask") || l.starts_with("  ask:"))
    {
        eprintln!("doctor | {l}");
    }
}

// Kludge 7.0.0 with its store closed (written from the announced lines;
// each one line on stderr, exit 1).
pub(crate) const KEYCHAIN_LOCKED: &str =
    include_str!("../testdata/kludge-7.0-keychain-locked-stderr.txt");
pub(crate) const KEYCHAIN_OSSTATUS: &str =
    include_str!("../testdata/kludge-7.0-keychain-osstatus-stderr.txt");
pub(crate) const ENCRYPT_REFUSED: &str =
    include_str!("../testdata/kludge-7.0-encrypt-refused-stderr.txt");
pub(crate) const NO_KEY: &str = include_str!("../testdata/kludge-7.0-no-key-stderr.txt");
pub(crate) const RESTART_HINT: &str =
    "Kludge needs a restart to encrypt its store: kludge server restart";

/// Every row at `path` for `q` once nothing loads, as `texts`.
pub(crate) fn shown_at(k: &mut KludgeSource, path: &[usize], q: &str) -> Vec<String> {
    texts(&rows_of(k, path, q))
}

/// Pluck never restarts the server, recovers, imports or unlocks the
/// store itself.
pub(crate) fn never_fixed_by_pluck(f: &Fake) {
    for c in calls(f) {
        for verb in [
            ["server", "restart"],
            ["db", "recover"],
            ["db", "import"],
            ["db", "unlock"],
        ] {
            assert!(!c.starts_with(&args(&verb)), "{c:?}");
        }
    }
}

#[test]
fn a_store_that_did_not_open_7_0_is_each_views_hint_never_an_empty_list() {
    let locked = format!("{}. {}", KEYCHAIN_LOCKED.trim(), parse::UNLOCK);
    for (said, hint) in [
        (KEYCHAIN_LOCKED, locked.clone()),
        (KEYCHAIN_OSSTATUS, KEYCHAIN_OSSTATUS.trim().to_string()),
        (ENCRYPT_REFUSED, RESTART_HINT.to_string()),
        (NO_KEY, NO_KEY.trim().to_string()),
        // 7.1.0, headless, a build the Keychain has not allowed yet.
        (
            include_str!("../testdata/kludge-7.1-cannot-read-key-stderr.txt"),
            "Open a terminal and run `kludge db unlock`".to_string(),
        ),
    ] {
        let (mut k, f) = fake();
        // The DB tables found while it opened, then it closed.
        let p = db_table(&mut k, "env/profiles");
        *f.closed.lock().unwrap() = Some(said);
        let want = vec![format!("({hint})")];
        // HTTP's collections, a table's rows, DB's tables (asked again):
        // the hint alone, with no exit code.
        let mut h = crate::sources::http::with_runner(f.clone(), PathBuf::from("/x/kludge"));
        assert_eq!(shown_at(&mut h, &[1], ""), want, "http ls");
        assert_eq!(shown_at(&mut k, &p, ""), want, "db rows");
        k.reload(&[5]);
        assert_eq!(shown_at(&mut k, &[5], ""), want, "db list");
        // Notes: the hint where the categories would be.
        let notes = shown_at(&mut k, &[2], "");
        assert!(notes.contains(&want[0]), "notes ls: {notes:?}");
        // A code search: the hint, no embeddings check offered, and the
        // server and the check never asked about it.
        assert_eq!(texts(&searched(&mut k, &[0, 0], "fib")), want, "kg search");
        assert!(calls_of(&f, ["embeddings", "check"]).is_empty());
        assert!(calls_of(&f, ["server", "status"]).is_empty());
        // A value: its detail says why.
        let id = k.insert(Built::leaf(
            "dev",
            "",
            Item::DbRow {
                table: "env/profiles".into(),
                key: "dev".into(),
                masked: true,
            },
        )) as u64;
        k.open_detail(id, &waker());
        assert_eq!(
            loaded(&mut k, id).body,
            Body::Failed(hint.clone()),
            "db get"
        );
        // The Ask row's hint, then an ask's footer.
        let ask = [k.ask_child().unwrap()];
        searched(&mut k, &ask, "fib");
        let t = Instant::now();
        while k.ask_verb.is_none() && t.elapsed() < Duration::from_secs(2) {
            k.receive();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            hint_of(&k.rows_at(&ask, 0, "fib")[0]),
            hint,
            "ask --dry-run"
        );
        while k.take_status().is_some() {}
        asked(&mut k, "fib");
        assert_eq!(status_soon(&mut k), Some(format!("Ask: {hint}")), "ask");
        never_fixed_by_pluck(&f);
    }
}

#[test]
fn any_other_stderr_line_is_shown_as_before_with_its_exit_code() {
    let (mut k, f) = fake();
    *f.closed.lock().unwrap() = Some("kludge: db list: the disk is full\n");
    assert_eq!(
        shown_at(&mut k, &[5], ""),
        ["(kludge: db list: the disk is full (exit 1))"]
    );
}

#[test]
fn the_doctor_shows_each_calls_hint_when_the_store_did_not_open() {
    let (_, f) = fake();
    *f.closed.lock().unwrap() = Some(ENCRYPT_REFUSED);
    let r = doctor::report_with(
        Some(&*f),
        Some(std::path::Path::new("/x/kludge")),
        "in a test",
    );
    let hint = format!("  hint: {RESTART_HINT}\n");
    // kg roots, kg search, notes ls, http ls, embeddings check, ask.
    assert_eq!(r.matches(&hint).count(), 6, "{r}");
    assert!(r.contains(&format!("  stderr: {}\n{hint}", ENCRYPT_REFUSED.trim())));
    assert!(!r.contains("$ kludge --version\n  exit 1"), "{r}");
    never_fixed_by_pluck(&f);
}

/// 3.17.1: Kludge 7.1.0 takes `-` for the typed text of `notes search`,
/// `kg search`, `kg symbol` and `kg show` and reads it from stdin; Pluck
/// sends it there, so it is never in argv (`ps`, EDR argv logging). An
/// older Kludge (7.0.0, or one with no version line) keeps argv.
#[test]
fn kludge_7_1_gets_the_typed_text_on_stdin_and_older_ones_in_argv() {
    let levels: [([usize; 2], [&str; 2], &str, &str); 4] = [
        ([2, 0], ["notes", "search"], "codelldb", "# Rust — codelldb"),
        ([2, 1], ["notes", "search"], "debugger", "repo: python"),
        ([0, 0], ["kg", "search"], "fibonacci", "main"),
        ([0, 1], ["kg", "symbol"], "mai", "main"),
    ];
    for version in [
        include_str!("../testdata/kludge-7.1-version.txt"),
        "kludge 7.0.0\n",
        "",
    ] {
        let stdin = version.contains("7.1.0");
        let (mut k, f) = fake();
        *f.version.lock().unwrap() = version;
        settle(&mut k, &[2], "", |k| !loading(k, &[2]));
        for (path, verb, q, want) in levels {
            let rows = searched(&mut k, &path, q);
            assert!(
                texts(&rows).contains(&want.to_string()),
                "{version:?} {path:?}: the same hits either way: {:?}",
                texts(&rows)
            );
            let ran = calls_of(&f, verb).pop().unwrap();
            if stdin {
                assert_eq!(ran[2], "-", "{path:?}: {ran:?}");
                assert!(
                    f.inputs
                        .lock()
                        .unwrap()
                        .iter()
                        .any(|(a, i)| *a == ran && i == q),
                    "{path:?}: {q:?} went to stdin"
                );
            } else {
                assert_eq!(ran[2], q, "{version:?} {path:?}: argv as before");
            }
        }
        // `kg show`, typed (Run) and a hit's: the symbol the same way.
        let show = [0, 2];
        let w = waker();
        k.visit(&show, "python:main.py#main", &w);
        let rows = k.rows_at(&show, 0, "python:main.py#main");
        let Action::Detail(id) = k.activate(&rows[0]) else {
            panic!()
        };
        k.open_detail(id, &w);
        let ran = called(&f, ["kg", "show"]);
        if stdin {
            assert_eq!(ran[2..], ["-"]);
            assert!(
                f.inputs
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|(a, i)| a[..2] == ["kg", "show"] && i == "python:main.py#main")
            );
        } else {
            assert_eq!(ran[2], "python:main.py#main");
        }
        // The version is asked once per source, not per search.
        let asked = calls(&f).iter().filter(|c| c[..] == ["--version"]).count();
        assert_eq!(asked, 1, "{version:?}");
        // With stdin, no call carries any typed text in its argv.
        if stdin {
            for (_, _, q, _) in levels {
                assert!(
                    !calls(&f).iter().any(|c| c.iter().any(|a| a == q)),
                    "{q:?} in argv: {:?}",
                    calls(&f)
                );
            }
            assert!(
                !calls(&f)
                    .iter()
                    .any(|c| c.contains(&"python:main.py#main".into()))
            );
        } else {
            assert!(f.inputs.lock().unwrap().is_empty(), "nothing on stdin");
        }
    }
    // Other verbs keep their words: `kg neighbourhood` is not on 7.1.0's
    // list (docs/security.md says so).
    assert!(!QueryKind::Run(RunVerb::Neighbourhood).takes_stdin());
    assert!(!QueryKind::ImportFile.takes_stdin());
    assert_eq!(
        QueryKind::KgSearch.call("fib", true),
        (
            ["kg", "search", "-", "--k", "20", "--json"]
                .map(String::from)
                .to_vec(),
            Some("fib".into())
        )
    );
    assert_eq!(QueryKind::KgSearch.call("fib", false).1, None);
}

// ───────── 3.20.0: a code hit's lines, browsed ─────────

#[test]
fn a_code_hits_lines_are_a_code_view_and_its_row_is_coloured() {
    use crate::sources::Tone;
    let (mut k, f) = fake();
    let search = [0, 0]; // Code index › Search
    let rows = searched(&mut k, &search, "main");
    assert_eq!(texts(&rows), ["main", "main.py"]);
    let node = |r: &Row| match r {
        Row::Node { id, .. } => *id,
        _ => unreachable!(),
    };
    let (hit, chunk) = (node(&rows[0]), node(&rows[1]));
    // The row: the symbol in the accent, `[fn]`, the file's name, the
    // lines a number, the repo dim after them (3.21.0), the score faint.
    let Row::Node { text, hint, .. } = &rows[0] else {
        unreachable!()
    };
    let (t, h) = k
        .row_spans(hit, text, hint, usize::MAX)
        .expect("a hit is coloured");
    assert_eq!((t[0].text.as_str(), t[0].tone), ("main", Tone::Key));
    assert_eq!((h[0].text.as_str(), h[0].dim), ("[fn]", true));
    assert!(h.iter().any(|s| s.text == "  python" && s.dim));
    assert!(h.iter().any(|s| s.text == "main.py" && !s.dim));
    assert!(h.iter().any(|s| s.text == ":20-28" && s.tone == Tone::Num));
    assert!(
        h.iter()
            .any(|s| s.text == "  0.62" && s.tone == Tone::Faint)
    );
    assert_eq!(k.row_spans(INFO_ID, "x", "y", usize::MAX), None);
    // Its lines: `kg show --json`, a code view once they are here.
    assert_eq!(k.code_view(hit), None, "not before its lines");
    k.open_detail(hit, &waker());
    assert_eq!(
        called(&f, ["kg", "show"])[2..],
        ["python:main.py#main", "--json"]
    );
    settle(&mut k, &search, "main", |k| {
        k.detail(hit).unwrap().body != Body::Loading
    });
    assert_eq!(
        k.code_view(hit),
        Some(CodeView {
            file: "/Users/vgupta/source/python/main.py".into(),
            label: "python/main.py".into(),
            first: 20,
            lines: 9,
            hit: 20,
            link: None,
        })
    );
    assert!(body_text(&k.detail(hit).unwrap().body).starts_with("def main() -> None:\n"));
    // A hit with no symbol: its snippet, from its line.
    let cv = k.code_view(chunk).expect("a snippet is code too");
    assert_eq!((cv.first, cv.lines, cv.hit), (31, 2, 31));
    // Ctrl+Shift+e's command: Kludge at a line, in the place picker.
    assert_eq!(
        k.open_at(hit, 23),
        Some(Op::Pick {
            argv: vec![
                "/x/kludge".into(),
                "/Users/vgupta/source/python/main.py:23".into()
            ],
            root: Some("/Users/vgupta/source/python".into())
        })
    );
    assert!(k.is_hit(hit) && k.is_hit(chunk) && !k.is_hit(INFO_ID));
    assert_eq!(k.open_at(INFO_ID, 1), None);
}

#[test]
fn kg_show_json_with_notes_and_what_kludge_said() {
    let s = parse::kg_show(KG_SHOW_NOTES_JSON).unwrap();
    assert_eq!((s.start, s.code_lines()), (20, 9));
    let spans = s.spans(
        "kludge: kg show: the file has changed since it was indexed (8 of 9 lines) - kludge kg index\n",
    );
    let text = body_text(&Body::Rich {
        spans,
        truncated: false,
        run: None,
    });
    let (code, rest) = text.split_at(text.find("[\n-- notes").unwrap());
    assert_eq!(code.lines().count(), 9);
    assert_eq!(
        rest,
        "[\n-- notes linking python:main.py#main:\n]  Decision: cache users  (line 3)\n  \
         main.py overview  (line 1, the file)\n[\nkludge: kg show: the file has changed since \
         it was indexed (8 of 9 lines) - kludge kg index\n]"
    );
    // Not its JSON (cut, or an answer Pluck cannot read): text, as before.
    let plain = Output {
        text: "def main():\n".into(),
        truncated: false,
        stderr: String::new(),
    };
    assert!(matches!(code_payload(plain), Payload::Text(Ok(_))));
    let cut = Output {
        text: KG_SHOW_JSON.into(),
        truncated: true,
        stderr: String::new(),
    };
    assert!(matches!(code_payload(cut), Payload::Text(Ok((_, true)))));
}

// ───────── 3.21.0: JSON in every view, a code hit's preview ─────────

/// A leaf for `item` in the tree, its detail opened and loaded.
fn opened(k: &mut KludgeSource, text: &str, item: Item) -> (u64, Detail) {
    let id = k.insert(Built::leaf(text, "", item)) as u64;
    k.open_detail(id, &waker());
    (id, loaded(k, id))
}

/// The detail's spans (a formatted one is `Body::Rich`).
fn rich(d: &Detail) -> Vec<Span> {
    match &d.body {
        Body::Rich { spans, .. } => spans.clone(),
        b => panic!("not formatted: {b:?}"),
    }
}

/// A formatted body as the viewer finds it.
fn doc_of(d: &Detail) -> crate::sources::http::jsonview::Doc {
    crate::sources::http::jsonview::Doc::from_spans(&rich(d)).expect("a JSON block")
}

#[test]
fn an_s3_object_and_a_valkey_value_that_are_json_are_formatted_and_copy_as_stored() {
    use crate::sources::Tone;
    let (mut k, f) = fake();
    let (id, d) = opened(
        &mut k,
        "app.json",
        Item::S3Key {
            bucket: "fake-bucket".into(),
            key: "config/app.json".into(),
        },
    );
    assert!(calls(&f).iter().any(|c| c[..3] == ["cloud", "s3", "get"]));
    let spans = rich(&d);
    // Pretty, in the order it came, coloured as a send's body.
    assert!(shown(&d).starts_with("{\n  \"service\": \"fake-orders\",\n  \"retries\": 3,"));
    assert!(
        spans
            .iter()
            .any(|s| s.text == "\"retries\"" && s.tone == Tone::Key)
    );
    assert!(spans.iter().any(|s| s.text == "3" && s.tone == Tone::Num));
    // Its password masked, as HTTP masks one.
    assert!(
        spans
            .iter()
            .any(|s| s.secret && s.text == "fake-s3-password-0001")
    );
    assert!(!shown(&d).contains("fake-s3-password-0001"));
    // The viewer browses it; what it copies stays masked.
    let doc = doc_of(&d);
    let pw = (0..doc.len())
        .find(|&i| doc.path(i).as_deref() == Some(".db.password"))
        .unwrap();
    assert!(!doc.value(pw).unwrap().contains("fake-s3-password"));
    assert!(!doc.block_text(0).unwrap().contains("fake-s3-password"));
    // Ctrl+c: the object as stored; Ctrl+j: pretty. Both offered.
    let f2 = k.formatted(id).unwrap();
    assert!(f2.raw.starts_with("{\"service\":\"fake-orders\""));
    assert!(
        f2.secret,
        "a masked field keeps the copy out of the history"
    );
    assert!(
        k.detail_keys(id)
            .iter()
            .any(|h| h.ends_with("j copy pretty"))
    );
    // A Valkey value: its JSON string formatted below, under its path,
    // its token masked there too.
    let (_, d) = opened(
        &mut k,
        "session:7",
        Item::ValkeyKey {
            key: "session:7".into(),
        },
    );
    let text = shown(&d);
    assert!(text.contains("\n.session: formatted from a JSON string\n{\n  \"api_token\": "));
    assert!(!text.contains("fake-valkey-token-0002"), "{text}");
    assert!(
        rich(&d)
            .iter()
            .any(|s| s.secret && s.text == "fake-valkey-token-0002")
    );
    let doc = doc_of(&d);
    let inner = (0..doc.len())
        .filter(|&i| doc.path(i).as_deref() == Some("."))
        .nth(1)
        .expect("the string's block is a block too");
    assert!(!doc.block_text(inner).unwrap().contains("fake-valkey-token"));
    assert!(doc.block_text(inner).unwrap().contains("\"scopes\""));
    // A value that is one JSON string holding JSON: said so, formatted.
    let (_, d) = opened(
        &mut k,
        "prefs:7",
        Item::ValkeyKey {
            key: "prefs:7".into(),
        },
    );
    assert!(shown(&d).starts_with("formatted from a JSON string\n\n{\n  \"theme\": \"dark\","));
    // Not JSON: as it came.
    let (_, d) = opened(&mut k, "motd", Item::ValkeyKey { key: "motd".into() });
    assert!(matches!(&d.body, Body::Text { text, .. } if text.starts_with("hello {not json}")));
}

#[test]
fn a_dynamodb_item_is_formatted_with_its_json_attributes_expanded_and_secrets_masked() {
    let (mut k, _) = fake();
    let rows = parse::ddb_items(DDB_NESTED).unwrap();
    let mut it = rows.into_iter();
    let first = it.next().unwrap();
    let (id, d) = opened(&mut k, &first.text, first.item.clone());
    let text = shown(&d);
    // The item, then its `payload` string's JSON below it.
    assert!(text.starts_with("{\n  \"note\": \"plain text\","), "{text}");
    assert!(text.contains(
        "\n.payload: formatted from a JSON string\n{\n  \"items\": [\n    {\n      \"sku\": \"FAKE-1\""
    ));
    assert!(!text.contains(".note: formatted"), "plain text is no JSON");
    // Ctrl+c copies the item as it came (no expansions in it).
    let f = k.formatted(id).unwrap();
    assert!(!f.raw.contains("formatted from"));
    // The second: a secret in an expanded string, and a string whose name
    // says secret, never expanded (its mask is no JSON) nor shown.
    let second = it.next().unwrap();
    let (_, d) = opened(&mut k, &second.text, second.item.clone());
    let text = shown(&d);
    assert!(text.contains(".payload: formatted from a JSON string"));
    assert!(text.contains(".creds: formatted from a JSON string"));
    for fake in ["fake-ddb-secret-0003", "fake-ddb-password-0004"] {
        assert!(!text.contains(fake), "{fake} shown: {text}");
        let doc = doc_of(&d);
        for i in 0..doc.len() {
            assert!(
                !doc.value(i).unwrap_or_default().contains(fake),
                "{fake} copied"
            );
            assert!(
                !doc.block_text(i).unwrap_or_default().contains(fake),
                "{fake} exported"
            );
        }
    }
}

#[test]
fn a_hits_preview_is_built_from_its_snippet_with_no_call() {
    use crate::sources::Tone;
    let (mut k, f) = fake();
    let search = [0, 0];
    let rows = searched(&mut k, &search, "main");
    let id = |r: &Row| match r {
        Row::Node { id, .. } => *id,
        _ => unreachable!(),
    };
    let before = calls(&f).len();
    let p = k.hit_preview(id(&rows[0])).expect("a hit's preview");
    assert_eq!(
        (
            p.symbol.as_str(),
            p.kind.as_str(),
            p.at.as_str(),
            p.first,
            p.total
        ),
        ("main", "function", "python/main.py:20-28", 20, 9)
    );
    assert_eq!(p.place, "python/main.py:20");
    assert!(
        p.lines[0]
            .iter()
            .any(|s| s.text == "def" && s.tone == Tone::Kw)
    );
    assert_eq!(p.lit, None, "nothing says which lines matched");
    // A chunk in no symbol: no symbol, Pluck's word for its kind.
    let p = k.hit_preview(id(&rows[1])).unwrap();
    assert_eq!(
        (p.symbol.as_str(), p.kind.as_str(), p.first),
        ("", "chunk", 31)
    );
    assert_eq!(calls(&f).len(), before, "a preview is no call");
    assert!(!k.wants_lines(id(&rows[0])) && !k.wants_lines(id(&rows[1])));
    // A chunk holding the symbol asked for: its lines lit, its place the
    // symbol's; a hit with no snippet: no lines.
    let rows = searched(&mut k, &search, "contained");
    let p = k.hit_preview(id(&rows[0])).unwrap();
    assert_eq!(
        (p.symbol.as_str(), p.kind.as_str()),
        ("UserRepo.find", "method")
    );
    assert_eq!(p.at, "fakeproj/crates/fake-core/src/store/users.py:1-18");
    assert_eq!(p.place, "fakeproj/crates/fake-core/src/store/users.py:8");
    assert_eq!(k.hit_place(id(&rows[0])).as_deref(), Some(p.place.as_str()));
    assert_eq!(p.lit, Some((8, 13)));
    assert!(!p.is_lit(6) && p.is_lit(7) && p.is_lit(12) && !p.is_lit(13));
    let empty = k.hit_preview(id(&rows[1])).unwrap();
    assert!(empty.lines.is_empty() && empty.total == 0);
    // A symbol's hit has its signature only: worth `kg show` at rest,
    // once; its lines then are the preview's.
    let rows = searched(&mut k, &[0, 1], "mai");
    let sym = id(&rows[0]);
    assert_eq!(k.hit_preview(sym).unwrap().total, 1, "the signature");
    assert!(k.wants_lines(sym));
    k.open_detail(sym, &waker());
    loaded(&mut k, sym);
    assert!(k.has_lines(sym) && !k.wants_lines(sym));
    let p = k.hit_preview(sym).unwrap();
    assert_eq!((p.first, p.total), (20, 9));
}

// ───────── 3.31.1: wildcard search in an S3 folder ─────────

/// The rows at `path` for `q` once the folder's whole listing is in.
fn s3_rows(k: &mut KludgeSource, path: &[usize], q: &str) -> Vec<Row> {
    let searching = format!("({S3_SEARCHING})");
    settle(k, path, q, |k| {
        !texts(&k.rows_at(path, 0, q))
            .iter()
            .any(|t| t == "(loading…)" || *t == searching)
    });
    k.rows_at(path, 0, q)
}

/// The `--all` listings made so far.
fn s3_all_calls(f: &Fake) -> Vec<Vec<String>> {
    calls_of(f, ["cloud", "s3"])
        .into_iter()
        .filter(|c| c.iter().any(|a| a == "--all"))
        .collect()
}

/// 3.31.1: "the s3 bucket view is good. can it have wildcard search
/// within a folder?" (the user). A `*` or `?` typed at an S3 folder lists
/// it whole once (`--all`: the fake's second page too) and matches its
/// names, anchored, any case, never across a `/`; plain text filters as
/// before.
#[test]
fn a_wildcard_at_an_s3_folder_lists_it_whole_once_and_matches_its_names() {
    let (mut k, f) = fake();
    f.s3.store(true, Ordering::Relaxed);
    // Cloud › S3 › fake-bucket › logs/ (and logs/2026/ loaded too).
    let (s3, bucket, logs, y2026) = ([4, 0], [4, 0, 0], [4, 0, 0, 0], [4, 0, 0, 0, 0]);
    assert_eq!(texts(&rows_of(&mut k, &s3, "")), ["fake-bucket"]);
    assert_eq!(texts(&rows_of(&mut k, &bucket, "")), ["logs/", "README.md"]);
    // One page, as Kludge lists it without --all (3.32.0: its note says
    // more follow, so the last row says so).
    assert_eq!(
        texts(&rows_of(&mut k, &logs, "")),
        ["2026/", "app.json", "abc", "abbc", "notes.txt", S3_MORE]
    );
    assert_eq!(texts(&rows_of(&mut k, &y2026, "")), ["jan.json"]);
    // The hint at a folder (a bucket, a prefix), not at S3's buckets.
    assert_eq!(k.search_tip(&logs), Some(S3_TIP));
    assert_eq!(k.search_tip(&bucket), Some(S3_TIP));
    assert_eq!(k.search_tip(&s3), None);
    assert_eq!(S3_TIP, "* and ? match names in this folder");

    // Plain text filters as before: the loaded rows, subfolders' too,
    // and lists nothing.
    assert_eq!(
        texts(&rows_of(&mut k, &logs, "json")),
        ["jan.json", "app.json"]
    );
    assert!(s3_all_calls(&f).is_empty(), "plain text lists nothing");

    // The first wildcard: `searching all keys…` while the whole folder is
    // listed, on a thread.
    k.visit(&logs, "*.json", &waker());
    assert_eq!(
        texts(&k.rows_at(&logs, 0, "*.json")),
        [format!("({S3_SEARCHING})")]
    );
    // `*.json`: the names ending in `.json`, any case, the second page's
    // too (a subfolder by its name); not `app.json.bak`, and not the
    // subfolder's `jan.json` (a wildcard stays in its folder).
    assert_eq!(
        texts(&s3_rows(&mut k, &logs, "*.json")),
        ["app.json", "archive.json/", "Report-2026-11.JSON"]
    );
    assert_eq!(
        s3_all_calls(&f),
        [args(&[
            "cloud",
            "s3",
            "ls",
            "fake-bucket/logs/",
            "--all",
            "--json"
        ])]
    );
    // `?` is one character; `report-2026*` anchored at the start.
    assert_eq!(texts(&s3_rows(&mut k, &logs, "a?c")), ["abc"]);
    assert_eq!(
        texts(&s3_rows(&mut k, &logs, "REPORT-2026*")),
        ["Report-2026-11.JSON"]
    );
    assert_eq!(texts(&s3_rows(&mut k, &logs, "*bak")), ["app.json.bak"]);
    // Never across a `/`: the subfolder's key is no name here.
    assert_eq!(
        texts(&s3_rows(&mut k, &logs, "2026/j*")),
        ["(no name in this folder matches 2026/j*)"]
    );
    assert_eq!(texts(&s3_rows(&mut k, &logs, "2026*")), ["2026/"]);
    // Later wildcards reuse the listing: still the one call.
    assert_eq!(s3_all_calls(&f).len(), 1, "one --all per folder");

    // The page-2 rows are the folder's own: Enter on a subfolder goes in,
    // on a key opens it.
    let rows = s3_rows(&mut k, &logs, "*.json");
    let Action::Descend(i) = k.activate(&rows[1]) else {
        panic!("Enter on a subfolder descends")
    };
    let sub = k.resolve(&[4, 0, 0, 0, i]).unwrap();
    assert_eq!(
        k.nodes[sub].item,
        Item::S3Prefix {
            bucket: "fake-bucket".into(),
            prefix: "logs/archive.json/".into()
        }
    );
    let Row::Node { id, .. } = &rows[2] else {
        unreachable!()
    };
    assert_eq!(
        k.nodes[*id as usize].item,
        Item::S3Key {
            bucket: "fake-bucket".into(),
            key: "logs/Report-2026-11.JSON".into()
        }
    );
    // The folder now lists all of it with nothing typed, and plain text
    // filters that.
    assert_eq!(texts(&rows_of(&mut k, &logs, "")).len(), 8);
    assert_eq!(texts(&rows_of(&mut k, &logs, "bak")), ["app.json.bak"]);

    // Ctrl+r: the folder is one page again, and the next wildcard lists
    // it again (3.32.0: `a?c` starts with text, so only the keys that
    // start with `a`).
    k.reload(&logs);
    assert_eq!(texts(&rows_of(&mut k, &logs, "")).len(), 6);
    assert_eq!(texts(&s3_rows(&mut k, &logs, "a?c")), ["abc"]);
    assert_eq!(s3_all_calls(&f).len(), 2);
    assert_eq!(
        s3_all_calls(&f)[1],
        args(&["cloud", "s3", "ls", "fake-bucket/logs/a", "--all", "--json"])
    );
}

/// 3.31.1: a failed whole listing says why, once; a wildcard elsewhere
/// (S3's buckets, any other level) is plain text.
#[test]
fn a_failed_s3_listing_says_why_and_a_wildcard_elsewhere_is_text() {
    let (mut k, f) = fake();
    f.s3.store(true, Ordering::Relaxed);
    // fake-bucket's own `--all` is not in the fake: Kludge's credentials
    // error.
    let bucket = [4, 0, 0];
    rows_of(&mut k, &bucket, "");
    let rows = s3_rows(&mut k, &bucket, "*.md");
    assert_eq!(rows.len(), 1);
    assert!(
        texts(&rows)[0].starts_with("(cloud s3 ls: profile local has no AWS credentials"),
        "{:?}",
        texts(&rows)
    );
    s3_rows(&mut k, &bucket, "README*");
    assert_eq!(s3_all_calls(&f).len(), 1, "not asked again until a reload");
    // At S3's buckets `*` is text: nothing has a `*` in its name.
    assert_eq!(
        texts(&rows_of(&mut k, &[4, 0], "fake*")),
        Vec::<String>::new()
    );
    assert_eq!(s3_all_calls(&f).len(), 1);
}

// ───────── 3.32.0: big S3 folders ─────────

/// Cloud › S3 › fake-bucket › logs/ on the fake, `logs/` holding `big`
/// keys (0: the two pages), each level loaded.
fn s3_logs(big: usize) -> (KludgeSource, Arc<Fake>, [usize; 4]) {
    let (mut k, f) = fake();
    f.s3.store(true, Ordering::Relaxed);
    f.big.store(big, Ordering::Relaxed);
    let logs = [4, 0, 0, 0];
    for n in 2..=4 {
        rows_of(&mut k, &logs[..n], "");
    }
    (k, f, logs)
}

/// 3.32.0: "can you try it with s3 and other github loading a lot of
/// data?" (the user). A page of S3's 1,000 ends in `More keys may
/// follow` (from a Kludge that says nothing; one that says so is in the
/// 3.31.1 test), a page of 999 does not; Enter on it lists the folder
/// whole, once, and says so while it does.
#[test]
fn a_full_s3_page_offers_the_whole_folder_and_enter_lists_it_once() {
    for (n, more) in [(1000, true), (999, false)] {
        let (mut k, f, logs) = s3_logs(n);
        let rows = k.rows_at(&logs, 0, "");
        let t = texts(&rows);
        assert_eq!(t.len(), n + usize::from(more), "{n}");
        assert_eq!(t.last().map(String::as_str) == Some(S3_MORE), more, "{n}");
        if !more {
            continue;
        }
        let last = rows.last().unwrap();
        assert!(
            k.keys(last)
                .contains(&"Enter list the whole folder".to_string())
        );
        let Action::Kludge(Op::S3Whole(folder)) = k.activate(last) else {
            panic!("Enter on it lists the folder whole")
        };
        k.list_s3_whole(folder, &waker());
        assert_eq!(texts(&k.rows_at(&logs, 0, "")).last().unwrap(), S3_LISTING);
        // Typing the row's words finds no keys in it.
        assert_eq!(
            texts(&k.rows_at(&logs, 0, "more keys")),
            Vec::<String>::new()
        );
        k.list_s3_whole(folder, &waker());
        settle(&mut k, &logs, "", |k| {
            texts(&k.rows_at(&logs, 0, "")).last().map(String::as_str) != Some(S3_LISTING)
        });
        let t = texts(&k.rows_at(&logs, 0, ""));
        assert_eq!(t.len(), 1000, "the whole folder, no row about more");
        assert_eq!(
            s3_all_calls(&f),
            [args(&[
                "cloud",
                "s3",
                "ls",
                "fake-bucket/logs/",
                "--all",
                "--json"
            ])],
            "--all once"
        );
    }
}

/// 3.32.0: a wildcard that starts with text lists only the keys that
/// start with it (Kludge hands the prefix to S3 as given, `/` or not, and
/// names each key in full, so they are named below the folder as its own
/// rows are); the folder's rows stay its page. S3 compares that start as
/// typed: when nothing starts with it, the whole folder is listed once
/// and matched in any case. One that starts with `*` lists the whole
/// folder, as in 3.31.1.
#[test]
fn a_wildcard_that_starts_with_text_lists_only_those_keys() {
    let (mut k, f, logs) = s3_logs(0);
    let ls = |at: &str| args(&["cloud", "s3", "ls", at, "--all", "--json"]);
    assert_eq!(
        texts(&s3_rows(&mut k, &logs, "Report-2026*")),
        ["Report-2026-11.JSON"]
    );
    assert_eq!(s3_all_calls(&f), [ls("fake-bucket/logs/Report-2026")]);
    assert_eq!(
        texts(&rows_of(&mut k, &logs, "")).len(),
        6,
        "still the page"
    );
    // A longer start reads the same listing: a start with hits runs
    // nothing more, and the footer has nothing to say.
    assert_eq!(
        texts(&s3_rows(&mut k, &logs, "Report-2026-1*.json")),
        ["Report-2026-11.JSON"]
    );
    assert_eq!(s3_all_calls(&f).len(), 1);
    assert_eq!(k.busy_note(&logs, "Report-2026*"), None);
    // A subfolder found so opens (child `NARROW | node`).
    let rows = s3_rows(&mut k, &logs, "archive*");
    assert_eq!(texts(&rows), ["archive.json/"]);
    assert_eq!(s3_all_calls(&f)[1], ls("fake-bucket/logs/archive"));
    let Action::Descend(i) = k.activate(&rows[0]) else {
        panic!("Enter on a subfolder descends")
    };
    assert_ne!(i & NARROW, 0);
    let sub = k.resolve(&[4, 0, 0, 0, i]).unwrap();
    assert_eq!(
        k.nodes[sub].item,
        Item::S3Prefix {
            bucket: "fake-bucket".into(),
            prefix: "logs/archive.json/".into()
        }
    );
    assert!(k.resolve(&[4, 0, 0, i]).is_none(), "only below its folder");
    // S3 compares the start as typed: `report-2026` starts nothing, so
    // the whole folder is listed, once, and matched in any case; the
    // footer says why it took longer.
    assert_eq!(
        texts(&s3_rows(&mut k, &logs, "report-2026*")),
        ["Report-2026-11.JSON"]
    );
    assert_eq!(
        s3_all_calls(&f)[2..],
        [ls("fake-bucket/logs/report-2026"), ls("fake-bucket/logs/")],
        "the start, then the whole folder once"
    );
    assert_eq!(
        k.busy_note(&logs, "report-2026*").as_deref(),
        Some("no keys start with \"report-2026\"; searched the whole folder")
    );
    assert_eq!(
        texts(&s3_rows(&mut k, &logs, "report-2026*")),
        ["Report-2026-11.JSON"]
    );
    assert_eq!(s3_all_calls(&f).len(), 4, "once");
    // The whole folder is in: every wildcard reads it.
    assert_eq!(
        texts(&s3_rows(&mut k, &logs, "*.json")),
        ["app.json", "archive.json/", "Report-2026-11.JSON"]
    );
    assert_eq!(texts(&s3_rows(&mut k, &logs, "abb*")), ["abbc"]);
    assert_eq!(s3_all_calls(&f).len(), 4, "*.json and abb* asked nothing");
    assert_eq!(k.busy_note(&logs, "abb*"), None);
    // Text with a `/` before its wildcard is no name's start.
    assert_eq!(parse::glob_literal("2026/j*"), None);
    assert_eq!(parse::glob_literal("*.json"), None);
    assert_eq!(parse::glob_literal("report-2026*"), Some("report-2026"));
}

/// 3.32.0: a big folder's typed text goes to a worker: the job gives the
/// rows `rows_at` gives (plain text, a wildcard, a subfolder's hits), and
/// stops early once told to.
#[test]
fn an_s3_folders_worker_filter_gives_what_rows_at_gives() {
    let (mut k, _f, logs) = s3_logs(6000);
    assert_eq!(k.search_size(&logs, 0), 6000);
    assert!(k.rows_gen(&logs, 0).is_some(), "S3's rows are kept");
    assert!(k.rows_gen(&[4], 0).is_none(), "Cloud's are not");
    for q in ["key-0059", "KEY-00", "zzz", "*9.json", "key-005*"] {
        if parse::is_glob(q) {
            s3_rows(&mut k, &logs, q);
        }
        let want = texts(&k.rows_at(&logs, 0, q));
        let job = k.filter_job(&logs, 0, q).expect("a job");
        assert_eq!(texts(&job(&AtomicBool::new(false))), want, "{q}");
    }
    let job = k.filter_job(&logs, 0, "json").unwrap();
    assert!(job(&AtomicBool::new(true)).is_empty(), "stopped");
    // A subfolder opened already: its hits in its place.
    let (mut k, _f, logs) = s3_logs(0);
    rows_of(&mut k, &[4, 0, 0, 0, 0], "");
    let want = texts(&k.rows_at(&logs, 0, "json"));
    assert_eq!(want, ["jan.json", "app.json"]);
    let job = k.filter_job(&logs, 0, "json").unwrap();
    assert_eq!(texts(&job(&AtomicBool::new(false))), want);
    // The rows stay kept until something changes.
    let g = k.rows_gen(&logs, 0);
    k.visit(&logs, "", &waker());
    assert_eq!(k.rows_gen(&logs, 0), g, "a visit with nothing new");
    k.reload(&logs);
    assert_ne!(k.rows_gen(&logs, 0), g, "Ctrl+r");
}
