use super::*;
use std::sync::atomic::AtomicU32;

/// A named hash embedder (no model, no network) counting its embeds; `down`
/// makes it unavailable.
pub(crate) struct Named {
    pub model: String,
    pub calls: AtomicU32,
    pub down: Option<String>,
}

impl Named {
    pub(crate) fn new(model: &str) -> Arc<Self> {
        Arc::new(Self {
            model: model.into(),
            calls: AtomicU32::new(0),
            down: None,
        })
    }

    pub(crate) fn down(why: &str) -> Arc<Self> {
        Arc::new(Self {
            model: "m".into(),
            calls: AtomicU32::new(0),
            down: Some(why.into()),
        })
    }

    pub(crate) fn count(&self) -> u32 {
        self.calls.load(Ordering::Relaxed)
    }
}

impl kludge_kg::Embedder for Named {
    fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
        if let Some(d) = &self.down {
            return Err(d.clone());
        }
        self.calls.fetch_add(1, Ordering::Relaxed);
        Ok(kludge_kg::HashEmbedder::vector(text))
    }
    fn embed_if_resident(&self, text: &str) -> Result<Vec<f32>, String> {
        self.embed(text)
    }
    fn is_resident(&self) -> bool {
        self.down.is_none()
    }
    fn unavailable_reason(&self) -> Option<String> {
        self.down.clone()
    }
    fn name(&self) -> Option<(String, String)> {
        Some(("test".into(), self.model.clone()))
    }
}

/// A temp store.
pub(crate) fn store(tag: &str) -> Arc<kludge_storage::SqliteStore> {
    let dir = crate::search::test_dir(tag);
    Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap())
}

fn all(_: &str) -> bool {
    true
}

fn entry<'a>(es: &'a [KeyEntry], key: &str, source_has: &str) -> Option<&'a KeyEntry> {
    es.iter()
        .find(|e| e.key == key && e.source.contains(source_has))
}

/// Plan test "Entries": a reference line, a guide's list line (`- `k`:
/// what`) and table row, a fenced `kludge` line, the `VERBS` rows; the
/// slim build drops the addon tabs' lines; the question index attaches.
#[test]
fn entries_take_both_line_shapes_the_verbs_and_the_questions() {
    let es = entries_in(&all);
    // The reference: `- `zM` - ...` in the Editor's folding section.
    let zm = es
        .iter()
        .find(|e| e.key.contains("zM") && e.source.starts_with("ref:Editor tab"))
        .expect("zM from the reference");
    assert_eq!(zm.tab, "Editor");
    assert_eq!(zm.tab_key, Some("editor"));
    assert!(zm.section.contains("folding"), "{zm:?}");
    // A table row's shape (guides keep no key tables since the help
    // comes from the code's tables, so a fixture line stands in).
    let (key, what) = table_row("| `%` | The matching bracket; on a quote, its pair |")
        .expect("a table row");
    assert_eq!(key, "%");
    assert!(what.starts_with("The matching bracket"), "{what}");
    // A guide's list line with `: `.
    let chat = es
        .iter()
        .find(|e| e.key == "Esc" && e.what.starts_with("leave chat focus"))
        .expect("a `- `Esc`: ...` line");
    assert!(chat.source.starts_with("docs/guides/"), "{chat:?}");
    // A fenced `kludge ...` line, its comment the description.
    let bundle = es
        .iter()
        .find(|e| {
            e.key
                .starts_with("kludge config bundle export setup.toml --http")
        })
        .expect("a fenced command");
    assert!(bundle.what.contains("HTTP collections"), "{bundle:?}");
    // The VERBS tables.
    let compact = entry(&es, "kludge db compact [table]", "cli:kludge db").expect("db compact");
    assert_eq!(compact.tab, "CLI");
    assert!(compact.what.starts_with("Shrink the database file"));
    assert!(
        entry(
            &es,
            "kludge kg search <query|-> [--repo <root>] [--k n] [--json]",
            "cli:"
        )
        .is_some()
    );
    assert!(entry(&es, "kludge config bundle export <file|-> [--http]", "cli:").is_some());
    assert!(
        es.iter()
            .any(|e| e.key.starts_with("kludge keys [<query|->]"))
    );
    // The question index, on every entry of its section.
    let global: Vec<&KeyEntry> = es
        .iter()
        .filter(|e| e.source == "ref:Global keys > Global")
        .collect();
    assert!(global.len() > 5);
    for e in &global {
        assert!(
            e.questions
                .iter()
                .any(|q| q.contains("letter shortcuts to bring a tab up")),
            "{e:?}"
        );
    }
    // Every entry's text is ASCII-safe to show and has a key.
    assert!(es.iter().all(|e| !e.key.trim().is_empty()));

    // The slim build: no HTTP / Cloud / Notes / Settings lines.
    let slim = entries_in(&|k: &str| matches!(k, "editor" | "git" | "files"));
    for e in &slim {
        assert!(
            !matches!(e.tab_key, Some("http" | "cloud" | "notes" | "settings")),
            "{e:?}"
        );
        assert!(!e.source.starts_with("docs/guides/http.md"), "{e:?}");
        assert!(!e.source.starts_with("ref:HTTP tab"), "{e:?}");
    }
    assert!(slim.iter().any(|e| e.tab_key == Some("git")));
    assert!(slim.len() < es.len());
}

#[test]
fn key_alternatives_and_unticks() {
    assert_eq!(key_alternatives("zo / zc"), ["zo", "zc", "zo / zc"]);
    assert_eq!(
        key_alternatives("<leader> <leader> e / g / h"),
        [
            "<leader> <leader> e",
            "<leader> <leader> g",
            "<leader> <leader> h",
            "<leader> <leader> e / g / h"
        ]
    );
    assert_eq!(key_alternatives("i / <leader> i")[..2], ["i", "<leader> i"]);
    assert_eq!(unticks("`zR` / `zM`"), "zR / zM");
    assert_eq!(unticks("`` ` ``"), "`");
    assert_eq!(unticks("plain"), "plain");
    assert_eq!(
        list_line("- `i` (any tab): focuses the chat input."),
        Some(("i".into(), "(any tab): focuses the chat input.".into()))
    );
    assert_eq!(
        list_line("- `zo` / `zc`: open / close"),
        Some(("zo / zc".into(), "open / close".into()))
    );
    assert_eq!(
        list_line("- `AccessKeyId` and `SecretAccessKey` are required"),
        None
    );
    assert_eq!(
        table_row("| `a \\| b` | one | two |"),
        Some(("a | b".into(), "one - two".into()))
    );
    assert_eq!(table_row("| Key | Action |"), None);
    assert_eq!(
        command_line("kludge db compact   # shrink it"),
        Some(("kludge db compact".into(), "shrink it".into()))
    );
}

fn top_keys(ix: &KeyIndex, hits: &[Hit], n: usize) -> Vec<String> {
    hits.iter()
        .take(n)
        .map(|h| ix.entries[h.entry].key.clone())
        .collect()
}

/// Plan test "Search": an exact key first; `split` finds the editor's
/// split keys; "make the database file smaller" finds `kludge db compact`
/// with the hash embedder (lexical carries it).
#[test]
fn search_exact_key_split_and_the_database_file() {
    let ix = KeyIndex::shipped();
    let emb = Named::new("hash");
    let db = store("keys-search");
    build_table(db.as_ref(), db.as_ref(), emb.as_ref(), &ix, &mut |_, _| {}).unwrap();
    let rank = |q: &str| {
        let cos = cosines(db.as_ref(), emb.as_ref(), q).unwrap();
        ix.rank(q, Some(&cos))
    };
    let hits = rank("gc");
    assert!(
        key_alternatives(&ix.entries[hits[0].entry].key).contains(&"gc".to_string()),
        "{:?}",
        top_keys(&ix, &hits, 3)
    );
    let hits = rank("split");
    let top: Vec<&KeyEntry> = hits.iter().take(5).map(|h| &ix.entries[h.entry]).collect();
    assert!(
        top.iter()
            .any(|e| e.tab_key == Some("editor") && e.what.to_lowercase().contains("split")),
        "{:?}",
        top_keys(&ix, &hits, 5)
    );
    let hits = rank("make the database file smaller");
    assert!(
        top_keys(&ix, &hits, 3)
            .iter()
            .any(|k| k.starts_with("kludge db compact")),
        "{:?}",
        top_keys(&ix, &hits, 5)
    );
    // Text only, the same.
    let hits = ix.rank("make the database file smaller", None);
    assert!(
        top_keys(&ix, &hits, 3)
            .iter()
            .any(|k| k.starts_with("kludge db compact")),
        "{:?}",
        top_keys(&ix, &hits, 5)
    );
}

/// A small index (tests of the table: a few entries embed in no time).
fn small_index(extra: &str) -> KeyIndex {
    let e = |key: &str, what: &str| KeyEntry {
        key: key.into(),
        what: what.into(),
        tab: "Editor".into(),
        tab_key: Some("editor"),
        section: "Folding".into(),
        source: "ref:Editor tab > Editor - folding".into(),
        context: "Editor tab > Editor - folding".into(),
        questions: Vec::new(),
    };
    let mut v = vec![e("zM", "Close all folds"), e("zR", "Open all folds")];
    if !extra.is_empty() {
        v.push(e("za", extra));
    }
    KeyIndex::new(v)
}

/// Plan test "The table": built once, reused while the corpus hash and
/// the model match, rebuilt (only what changed) when the corpus moves,
/// dropped and rebuilt for another model; recorded in `vec/meta`.
#[test]
fn the_table_is_built_once_reused_and_rebuilt_on_a_change() {
    let db = store("keys-table");
    let ix = small_index("");
    let a = Named::new("a");
    assert!(table_current(db.as_ref(), a.as_ref(), &ix).is_err());
    let n = build_table(db.as_ref(), db.as_ref(), a.as_ref(), &ix, &mut |_, _| {}).unwrap();
    assert_eq!(n, 2);
    assert_eq!(a.count(), 2, "one embed per row");
    assert!(table_current(db.as_ref(), a.as_ref(), &ix).is_ok());
    let id = kludge_storage::vec_meta::recorded(db.as_ref(), KEYS_TABLE).unwrap();
    assert_eq!(
        (id.backend.as_str(), id.model.as_str(), id.dim),
        ("test", "a", 64)
    );
    assert_eq!(db.count(KEYS_TABLE).unwrap(), 2);
    // Reused: the CLI's exec builds nothing when it is current.
    let env = crate::keys_cmd::KeysEnv {
        kv: db.clone(),
        vec: db.clone(),
        embedder: a.clone(),
    };
    let cmd = crate::keys_cmd::parse(&["close".into(), "folds".into()]).unwrap();
    let out = crate::keys_cmd::exec_over(&env, &ix, &cmd);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(a.count(), 3, "one embed: the query");
    assert!(
        out.stdout.starts_with("zM  Close all folds"),
        "{}",
        out.stdout
    );

    // The corpus moved: only the new text is embedded, the gone one removed.
    let ix2 = small_index("Toggle a fold");
    assert!(table_current(db.as_ref(), a.as_ref(), &ix2).is_err());
    let before = a.count();
    let n = build_table(db.as_ref(), db.as_ref(), a.as_ref(), &ix2, &mut |_, _| {}).unwrap();
    assert_eq!(n, 1);
    assert_eq!(a.count() - before, 1, "only the new row");
    assert_eq!(db.count(KEYS_TABLE).unwrap(), 3);
    assert!(table_current(db.as_ref(), a.as_ref(), &ix2).is_ok());
    assert!(table_current(db.as_ref(), a.as_ref(), &ix).is_err());
    build_table(db.as_ref(), db.as_ref(), a.as_ref(), &ix, &mut |_, _| {}).unwrap();
    assert_eq!(
        db.count(KEYS_TABLE).unwrap(),
        2,
        "the gone text's row removed"
    );

    // Another model: every row embedded again, the record follows.
    let b = Named::new("b");
    assert!(
        table_current(db.as_ref(), b.as_ref(), &ix)
            .unwrap_err()
            .contains("a's, not b's")
    );
    let n = build_table(db.as_ref(), db.as_ref(), b.as_ref(), &ix, &mut |_, _| {}).unwrap();
    assert_eq!(n, 2);
    assert_eq!(
        kludge_storage::vec_meta::recorded(db.as_ref(), KEYS_TABLE)
            .unwrap()
            .model,
        "b"
    );
    assert!(table_current(db.as_ref(), b.as_ref(), &ix).is_ok());
    // It is listed like any vector table.
    let tables = kludge_storage::vec_meta::vector_tables(db.as_ref(), db.as_ref()).unwrap();
    assert!(tables.iter().any(|t| t.table == KEYS_TABLE && t.rows == 2));
}

/// Plan test "text-only fallback": an unavailable embedder searches the
/// text and says so on stderr, in `notes search`'s words; nothing built.
#[test]
fn no_embedder_is_text_only_with_the_stderr_line() {
    let db = store("keys-down");
    let env = crate::keys_cmd::KeysEnv {
        kv: db.clone(),
        vec: db.clone(),
        embedder: Named::down("no model files"),
    };
    let ix = small_index("");
    let cmd = crate::keys_cmd::parse(&["open".into(), "folds".into()]).unwrap();
    let out = crate::keys_cmd::exec_over(&env, &ix, &cmd);
    assert_eq!(out.code(), 0);
    assert_eq!(
        out.notes,
        ["kludge: vectors unavailable: no model files; text matches only"]
    );
    assert!(
        out.stdout.starts_with("zR  Open all folds"),
        "{}",
        out.stdout
    );
    assert!(kludge_storage::vec_meta::recorded(db.as_ref(), KEYS_TABLE).is_none());
}

/// Plan test "CLI": the rows, the `--json` shape, `--tab`, `-` from
/// stdin, the exit codes.
#[test]
fn the_cli_prints_rows_json_tab_stdin_and_exit_codes() {
    use crate::keys_cmd::{exec, parse};
    let db = store("keys-cli");
    let emb = Named::new("hash");
    let env = crate::keys_cmd::KeysEnv {
        kv: db.clone(),
        vec: db.clone(),
        embedder: emb.clone(),
    };
    let w = |s: &str| -> Vec<String> { s.split_whitespace().map(String::from).collect() };
    let out = exec(&env, &parse(&w("split -n 3")).unwrap());
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let lines: Vec<&str> = out.stdout.lines().collect();
    assert_eq!(lines.len(), 3, "{}", out.stdout);
    assert!(
        lines.iter().all(|l| l.ends_with(')') && l.contains(" > ")),
        "{}",
        out.stdout
    );
    assert!(out.stdout.is_ascii());
    // --json: the fields, best first.
    let out = exec(&env, &parse(&w("fold everything --json -n 4")).unwrap());
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    let rows = v.as_array().unwrap();
    assert_eq!(rows.len(), 4);
    for r in rows {
        for f in ["key", "what", "tab", "section", "source", "score"] {
            assert!(r.get(f).is_some(), "{f} in {r}");
        }
    }
    let scores: Vec<f64> = rows.iter().map(|r| r["score"].as_f64().unwrap()).collect();
    assert!(scores.windows(2).all(|p| p[0] >= p[1]), "{scores:?}");
    // --tab: only that tab's.
    let out = exec(&env, &parse(&w("stage --tab g --json")).unwrap());
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    assert!(!v.as_array().unwrap().is_empty());
    for r in v.as_array().unwrap() {
        assert_eq!(r["tab"], "Git", "{r}");
    }
    // `-`: the query from stdin.
    let mut cmd = parse(&w("-")).unwrap();
    let mut piped = crate::stdin_query::tests::Piped::new("fold everything\n");
    crate::stdin_query::resolve(&mut cmd.query, &mut piped).unwrap();
    assert_eq!(cmd.query, "fold everything");
    assert_eq!(exec(&env, &cmd).code(), 0);
    // A terminal stdin: exit 2, never read.
    let mut cmd = parse(&w("-")).unwrap();
    let mut tty = crate::stdin_query::tests::Piped::new("x");
    tty.tty = true;
    let out = crate::stdin_query::resolve(&mut cmd.query, &mut tty).unwrap_err();
    assert_eq!(out.code(), 2);
    // Nothing matches: exit 1 - with vectors too (a word no entry has is
    // no match, whatever is nearest) and text only.
    let out = exec(&env, &parse(&w("qqqzzzxx")).unwrap());
    assert_eq!(out.code(), 1, "{:?}", out.stdout);
    assert!(out.notes.is_empty() || out.notes[0].contains("nothing matches"));
    let env_down = crate::keys_cmd::KeysEnv {
        kv: db.clone(),
        vec: db.clone(),
        embedder: Named::down("off"),
    };
    let out = exec(&env_down, &parse(&w("qqqzzzxx")).unwrap());
    assert_eq!(out.code(), 1, "{:?}", out.stdout);
    assert!(
        out.notes
            .iter()
            .any(|n| n.contains("nothing matches `qqqzzzxx`"))
    );
    // A usage error: exit 2.
    let err = parse(&w("x --bogus")).unwrap_err();
    assert_eq!(
        crate::cli_out::Out::usage_error(crate::keys_cmd::USAGE, err).code(),
        2
    );
}

/// The chat answer: five lines and a sources line, ASCII.
#[test]
fn the_chat_answer_is_entries_then_sources() {
    let ix = KeyIndex::shipped();
    let found = Found {
        hits: ix.rank("fold everything", None),
        text_only: None,
    };
    let a = chat_answer(&ix, &found);
    let lines: Vec<&str> = a.lines().collect();
    assert_eq!(lines.len(), CHAT_HITS + 1, "{a}");
    assert!(lines[..CHAT_HITS].iter().all(|l| l.starts_with('`')), "{a}");
    assert!(lines[CHAT_HITS].starts_with("sources: "), "{a}");
    assert!(a.is_ascii());
    let none = Found {
        hits: Vec::new(),
        text_only: None,
    };
    assert!(chat_answer(&ix, &none).starts_with("No keybinding or command matches"));
}

/// The server's slot: the first search starts a build on its own thread
/// and answers text only meanwhile; once built, searches use the vectors
/// and nothing is built again.
#[test]
fn the_slot_builds_once_on_its_thread_and_answers_meanwhile() {
    let db = store("keys-slot");
    let emb = Named::new("hash");
    let slot = KeysSlot::new(db.clone(), emb.clone());
    slot.set_vec(db.clone());
    let (_, first) = slot.search("fold everything");
    assert!(first.text_only.is_some());
    assert!(!first.hits.is_empty(), "text matches meanwhile");
    assert_eq!(slot.build_count(), 1);
    let deadline = Instant::now() + Duration::from_secs(60);
    while slot.is_building() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let (_, second) = slot.search("fold everything");
    assert_eq!(second.text_only, None);
    let (_, third) = slot.search("split the window");
    assert_eq!(third.text_only, None);
    assert_eq!(slot.build_count(), 1, "built once");
}

/// A hash embedder named `test`/`model` whose calls `fail_from..fail_until`
/// (counted from 1) fail like a timed-out HTTP embed.
struct Flaky {
    model: String,
    calls: AtomicU32,
    fail_from: u32,
    fail_until: u32,
}

const SEND_ERROR: &str =
    "error sending request for url (http://127.0.0.1:9/api/embeddings): operation timed out";

impl Flaky {
    fn new(model: &str, fail_from: u32, fail_until: u32) -> Self {
        Self {
            model: model.into(),
            calls: AtomicU32::new(0),
            fail_from,
            fail_until,
        }
    }
    fn count(&self) -> u32 {
        self.calls.load(Ordering::Relaxed)
    }
}

impl kludge_kg::Embedder for Flaky {
    fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
        let n = self.calls.fetch_add(1, Ordering::Relaxed) + 1;
        if (self.fail_from..self.fail_until).contains(&n) {
            return Err(SEND_ERROR.into());
        }
        Ok(kludge_kg::HashEmbedder::vector(text))
    }
    fn embed_if_resident(&self, text: &str) -> Result<Vec<f32>, String> {
        self.embed(text)
    }
    fn is_resident(&self) -> bool {
        true
    }
    fn unavailable_reason(&self) -> Option<String> {
        None
    }
    fn name(&self) -> Option<(String, String)> {
        Some(("test".into(), self.model.clone()))
    }
}

/// `n` entries with distinct texts (more than one write batch).
fn wide_index(n: usize) -> KeyIndex {
    KeyIndex::new(
        (0..n)
            .map(|i| KeyEntry {
                key: format!("k{i}"),
                what: format!("action number {i}"),
                tab: "Editor".into(),
                tab_key: Some("editor"),
                section: "Wide".into(),
                source: "ref:Editor tab > Wide".into(),
                context: "Editor tab > Wide".into(),
                questions: Vec::new(),
            })
            .collect(),
    )
}

/// A build cut short by a failing embedder keeps every row it embedded
/// (the batches written, and the partial one), records the model, says
/// the next build resumes; the next build embeds only the rest, and the
/// CLI's line says how much is left.
#[test]
fn a_build_cut_short_resumes_without_re_embedding_the_finished_rows() {
    let db = store("keys-resume");
    let ix = wide_index(150);
    assert_eq!(ix.texts().len(), 150);
    let fresh = Flaky::new("f", u32::MAX, u32::MAX);
    assert_eq!(
        pending(db.as_ref(), db.as_ref(), &fresh, &ix).unwrap(),
        (150, 150)
    );
    assert!(crate::keys_cmd::build_line(150, 150).ends_with("- once per release"));

    // The 100th embed and every retry of it fail.
    let flaky = Flaky::new("f", 100, u32::MAX);
    let pauses = Mutex::new(Vec::new());
    let sleep = |d: Duration| pauses.lock().unwrap().push(d);
    let err = build_table_with(
        db.as_ref(),
        db.as_ref(),
        &flaky,
        &ix,
        &mut |_, _| {},
        &sleep,
    )
    .unwrap_err();
    assert_eq!(
        err,
        format!("{SEND_ERROR} (99 of 150 key texts embedded; the next build resumes)")
    );
    assert_eq!(flaky.count(), 99 + 3, "the failing text tried three times");
    assert_eq!(*pauses.lock().unwrap(), EMBED_RETRY.to_vec());
    assert_eq!(db.count(KEYS_TABLE).unwrap(), 99, "the partial batch kept");
    let id = kludge_storage::vec_meta::recorded(db.as_ref(), KEYS_TABLE).unwrap();
    assert_eq!((id.model.as_str(), id.dim), ("f", 64), "recorded up front");
    assert!(table_current(db.as_ref(), &flaky, &ix).is_err());
    assert_eq!(
        pending(db.as_ref(), db.as_ref(), &fresh, &ix).unwrap(),
        (51, 150)
    );
    assert_eq!(
        crate::keys_cmd::build_line(51, 150),
        "keys: resuming the key index: 51 of 150 texts left to embed into help/keys"
    );

    // The next build: only the 51 left.
    let n = build_table_with(
        db.as_ref(),
        db.as_ref(),
        &fresh,
        &ix,
        &mut |_, _| {},
        &|_| panic!("no retry"),
    )
    .unwrap();
    assert_eq!((n, fresh.count()), (51, 51));
    assert_eq!(db.count(KEYS_TABLE).unwrap(), 150);
    assert!(table_current(db.as_ref(), &fresh, &ix).is_ok());
    assert_eq!(
        pending(db.as_ref(), db.as_ref(), &fresh, &ix).unwrap(),
        (0, 150)
    );

    // Another model still starts over.
    let other = Flaky::new("g", u32::MAX, u32::MAX);
    assert_eq!(
        pending(db.as_ref(), db.as_ref(), &other, &ix).unwrap(),
        (150, 150)
    );
}

/// A record left with no table (a build that stopped between the two)
/// starts over without an error.
#[test]
fn a_record_without_its_table_starts_over() {
    let db = store("keys-record-only");
    let ix = small_index("");
    let id = kludge_storage::VecIdentity::new("test", "f", 64);
    kludge_storage::vec_meta::record(db.as_ref(), KEYS_TABLE, &id).unwrap();
    let emb = Flaky::new("f", u32::MAX, u32::MAX);
    let n = build_table_with(db.as_ref(), db.as_ref(), &emb, &ix, &mut |_, _| {}, &|_| {}).unwrap();
    assert_eq!(n, 2);
    assert!(table_current(db.as_ref(), &emb, &ix).is_ok());
}

/// A send error that clears on a retry costs a pause, not the build.
#[test]
fn a_transient_embed_error_is_retried() {
    let db = store("keys-retry");
    let ix = wide_index(70);
    // The 10th embed and its first retry fail; the second retry answers.
    let emb = Flaky::new("f", 10, 12);
    let pauses = Mutex::new(Vec::new());
    let sleep = |d: Duration| pauses.lock().unwrap().push(d);
    let n = build_table_with(db.as_ref(), db.as_ref(), &emb, &ix, &mut |_, _| {}, &sleep).unwrap();
    assert_eq!(n, 70);
    assert_eq!(emb.count(), 72, "two failed tries");
    assert_eq!(*pauses.lock().unwrap(), EMBED_RETRY.to_vec());
    assert_eq!(db.count(KEYS_TABLE).unwrap(), 70);
    assert!(table_current(db.as_ref(), &emb, &ix).is_ok());
}

// ------------------------------------------------------- measurement

/// Whether `required` (an eval item's first key) is in `e`, whitespace
/// ignored. A short key (one word, at most 6 characters): a token of the
/// entry's key (split at spaces, `/ | , ( )`) is it, or starts with it
/// (`gc` in `gcc`, `:w` in `:wq`), or the description has it backticked.
/// A longer one: the key or the description contains it (a command's
/// literal words before its first `<placeholder>` will do).
pub(crate) fn hit(required: &str, e: &KeyEntry) -> bool {
    let squash = |s: &str| s.split_whitespace().collect::<String>();
    let r = squash(required);
    if key_alternatives(&e.key).iter().any(|a| squash(a) == r) {
        return true;
    }
    if !required.contains(' ') && required.chars().count() <= 6 {
        let tokens = e
            .key
            .split(|c: char| c.is_whitespace() || "/|,()".contains(c))
            .filter(|t| !t.is_empty());
        return tokens
            .into_iter()
            .any(|t| t == required || (required.chars().count() >= 2 && t.starts_with(required)))
            || e.what.contains(&format!("`{required}`"));
    }
    let mut forms = vec![r];
    if let Some(i) = required.find(" <")
        && required[..i].split_whitespace().count() >= 2
    {
        forms.push(squash(&required[..i]));
    }
    let hay = [squash(&e.key), squash(&e.what)];
    hay.iter()
        .any(|h| forms.iter().any(|f| h.contains(f.as_str())))
}

/// The plan's measurement: top-1 / top-3 / top-5 over the kludge items of
/// `docs/slm/chat-eval.jsonl` with the real BGE small model, and each
/// miss. `KLUDGE_KEYS_MODEL_DIR` = the models root (holding
/// `bge-small-en-v1.5/`); skipped when unset. `KLUDGE_KEYS_DB` keeps the
/// built table between runs (default: a temp store).
#[test]
#[ignore]
fn measure_key_search() {
    let Some(dir) = std::env::var_os("KLUDGE_KEYS_MODEL_DIR") else {
        eprintln!("skipped: KLUDGE_KEYS_MODEL_DIR unset");
        return;
    };
    let mut cfg = kludge_config::EmbeddingsConfig {
        backend: kludge_config::EmbeddingBackend::Bundled,
        model: "bge-small-en-v1.5".into(),
        ..Default::default()
    };
    cfg.bundled.model_dir = dir.to_string_lossy().into_owned();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let client = Arc::new(kludge_agents::embeddings::EmbeddingClient::new(cfg));
    let emb = kludge_agents::embeddings::KgEmbedder::shared(client, rt.handle().clone());
    let db = match std::env::var_os("KLUDGE_KEYS_DB") {
        Some(p) => {
            Arc::new(kludge_storage::SqliteStore::open(std::path::PathBuf::from(p)).unwrap())
        }
        None => store("keys-measure"),
    };
    let ix = KeyIndex::shipped();
    let started = Instant::now();
    let built = build_table(db.as_ref(), db.as_ref(), emb.as_ref(), &ix, &mut |_, _| {}).unwrap();
    eprintln!(
        "entries {} (distinct texts {}), embedded {built} in {:.1}s",
        ix.entries.len(),
        ix.texts().len(),
        started.elapsed().as_secs_f32()
    );
    let mut items = Vec::new();
    for l in help_corpus_eval().lines() {
        let v: serde_json::Value = serde_json::from_str(l).unwrap();
        if v["kind"] != "kludge" {
            continue;
        }
        let req = v["required"][0].as_str().unwrap_or("").to_string();
        items.push((
            v["id"].as_str().unwrap().to_string(),
            v["q"].as_str().unwrap().to_string(),
            req,
        ));
    }
    // Each question's cosines once (the query embed), timed.
    let mut embed_ms: Vec<f64> = Vec::new();
    let cos: Vec<HashMap<String, f32>> = items
        .iter()
        .map(|(_, q, _)| {
            let t = Instant::now();
            let c = cosines(db.as_ref(), emb.as_ref(), q).unwrap();
            embed_ms.push(t.elapsed().as_secs_f64() * 1000.0);
            c
        })
        .collect();
    embed_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    eprintln!(
        "query embed + vector search: p50 {:.1} ms",
        embed_ms[embed_ms.len() / 2]
    );
    let report = |label: &str, p: &KeyParams, vectors: bool, show: bool| -> usize {
        let (mut t1, mut t3, mut t5) = (0, 0, 0);
        let mut misses = Vec::new();
        let mut ms = Vec::new();
        for (k, (id, q, req)) in items.iter().enumerate() {
            let t = Instant::now();
            let hits = ix.rank_with(q, vectors.then(|| &cos[k]), p);
            ms.push(t.elapsed().as_secs_f64() * 1000.0);
            let rank = hits
                .iter()
                .take(5)
                .position(|h| hit(req, &ix.entries[h.entry]));
            match rank {
                Some(0) => {
                    t1 += 1;
                    t3 += 1;
                    t5 += 1
                }
                Some(1 | 2) => {
                    t3 += 1;
                    t5 += 1
                }
                Some(_) => t5 += 1,
                None => {}
            }
            if !matches!(rank, Some(0..=2)) {
                misses.push(format!(
                    "  {id} [{req}] {q:?} rank {} -> {:?}",
                    rank.map_or("-".to_string(), |r| (r + 1).to_string()),
                    top_keys(&ix, &hits, 3)
                ));
            }
        }
        ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let n = items.len();
        eprintln!(
            "{label}: top-1 {t1}/{n} ({:.0}%)  top-3 {t3}/{n} ({:.0}%)  top-5 {t5}/{n} ({:.0}%)  rank p50 {:.2} ms",
            100.0 * t1 as f64 / n as f64,
            100.0 * t3 as f64 / n as f64,
            100.0 * t5 as f64 / n as f64,
            ms[n / 2]
        );
        if show {
            eprintln!("{label} misses (not in the top 3):");
            for m in misses {
                eprintln!("{m}");
            }
        }
        t3
    };
    let p = KeyParams::default();
    report("hybrid (shipped)", &p, true, true);
    report("text only", &p, false, true);
    let vec_only = KeyParams {
        vec_weight: 1.0,
        qvec_weight: 0.0,
        ..p.clone()
    };
    report("vectors only", &vec_only, true, false);
    if std::env::var_os("KLUDGE_KEYS_SWEEP").is_some() {
        let mut best: Vec<(usize, String)> = Vec::new();
        for vw in [0.2, 0.3, 0.4, 0.5] {
            for qvw in [0.0, 0.1, 0.2, 0.3, 0.4] {
                for qw in [0.0, 0.25, 0.5] {
                    for depth in [30, 60, 120] {
                        let q = KeyParams {
                            vec_weight: vw,
                            qvec_weight: qvw,
                            question_weight: qw,
                            fuse_depth: depth,
                        };
                        let label = format!("vec {vw} qvec {qvw} q {qw} depth {depth}");
                        best.push((report(&label, &q, true, false), label));
                    }
                }
            }
        }
        best.sort();
        for b in &best[best.len().saturating_sub(25)..] {
            eprintln!("best: {b:?}");
        }
    }
}

fn help_corpus_eval() -> &'static str {
    include_str!("../../../docs/slm/chat-eval.jsonl")
}
