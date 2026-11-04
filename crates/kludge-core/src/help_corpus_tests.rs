//! `help_corpus`: the shipped corpus, retrieval, packing and the slot.
//! No model: vectors come from `kludge_kg::HashEmbedder` or a counting /
//! gated fake around it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::*;

/// The shipped corpus over the hash embedder, vectors in.
fn hashed_index() -> HelpIndex {
    let ix = HelpIndex::new(corpus_chunks(&HashMap::new()));
    let v: Vec<Vec<f32>> = ix
        .chunks
        .iter()
        .map(|c| kludge_kg::HashEmbedder::vector(&c.indexed_text()))
        .collect();
    assert!(ix.set_vectors(v));
    ix
}

/// The top `n` chunks of `q` over the shipped corpus with the hash
/// embedder's vectors.
fn top_chunks<'a>(ix: &'a HelpIndex, q: &str, n: usize) -> Vec<&'a Chunk> {
    let qv = kludge_kg::HashEmbedder::vector(q);
    ix.rank(q, Some(&qv))
        .order
        .iter()
        .take(n)
        .map(|&i| &ix.chunks[i])
        .collect()
}

/// Plan test 5: each question has the section that answers it in its
/// top 3 (`kludge_kg::HashEmbedder` vectors, no model).
// Its HTTP question needs the HTTP guide in the build.
#[cfg(feature = "tab-http")]
#[test]
fn retrieval_finds_the_key() {
    let ix = hashed_index();
    type Want = fn(&Chunk) -> bool;
    let cases: [(&str, &str, Want); 5] = [
        ("how do I fold all hunks", "the Git preview's `zM`", |c| {
            c.heading.starts_with("Git tab") && c.text.contains("zM")
        }),
        (
            "copy a PR url",
            "the Git PR create flow (its URL copied)",
            |c| c.heading.starts_with("Git tab") && c.text.contains("PR") && c.text.contains("URL"),
        ),
        (
            "import a postman collection",
            "docs/guides/http.md#Import",
            |c| c.source == "docs/guides/http.md#Import",
        ),
        ("switch profile", "`<leader> p`", |c| {
            c.text.contains("`<leader> p`")
        }),
        ("end a session", "the quit confirm", |c| {
            c.text.contains("ends this session") || c.text.contains("end this session?")
        }),
    ];
    let mut report = String::new();
    let mut ok = true;
    for (q, what, want) in cases {
        let got = top_chunks(&ix, q, 3);
        let hit = got.iter().position(|c| want(c));
        ok &= hit.is_some();
        report.push_str(&format!(
            "{q:?} -> {what}: {}\n",
            hit.map_or("MISSED".into(), |i| format!("#{}", i + 1))
        ));
        for c in &got {
            report.push_str(&format!("    {} ({})\n", c.heading, c.source));
        }
    }
    eprintln!("{report}");
    assert!(ok, "{report}");
}

/// Plan test 6: the excerpts never pass the budget by estimate, a chunk
/// is never cut, and a question under the relevance floor gets none.
#[test]
fn packing_respects_the_budget() {
    let ix = hashed_index();
    for budget in [150, 400, 700, 1000, 2000] {
        for q in [
            "how do I fold all hunks",
            "import a postman collection",
            "switch profile",
        ] {
            let qv = kludge_kg::HashEmbedder::vector(q);
            let r = ix.rank(q, Some(&qv));
            let Some(p) = ix.pack(&r, budget, &PackAdjust::default()) else {
                assert!(budget < 400, "{q} at {budget}: nothing packed");
                continue;
            };
            let Attachment::Text { label, body } = &p.attachment else {
                panic!("a text attachment")
            };
            assert!(kludge_kg::est_tokens(body) <= budget, "{q} at {budget}");
            assert_eq!(p.tokens, kludge_kg::est_tokens(body));
            assert!(label.starts_with("kludge reference ("), "{label}");
            assert!(label.contains(&format!("~{} tokens", p.tokens)), "{label}");
            assert!(!label.contains("lexical only"), "vectors were in");
            assert!(body.starts_with(EXCERPT_INTRO));
            for &i in &p.chunks {
                // Whole: the chunk's own text is in the body as it is.
                assert!(
                    body.contains(ix.chunks[i].excerpt().trim_end()),
                    "{q}: chunk {i} cut"
                );
                assert!(
                    !ix.chunks[i].in_system,
                    "the fixed prompt's keys are not repeated"
                );
            }
        }
    }
    // Under the floor: nothing, whatever the budget.
    for q in [
        "write unit tests for this",
        "what does this function do",
        "refactor this",
        "",
    ] {
        let qv = kludge_kg::HashEmbedder::vector(q);
        let r = ix.rank(q, Some(&qv));
        assert!(r.relevance < RELEVANCE_FLOOR, "{q}: {}", r.relevance);
        assert!(ix.pack(&r, 5000, &PackAdjust::default()).is_none(), "{q}");
    }
    // A backticked key the corpus has is about kludge; a function name
    // is not.
    let known = |t: &str| ix.bm25.postings.contains_key(t);
    assert!(is_about_kludge("what does `zM` do", &known));
    assert!(!is_about_kludge("write tests for `parse_args`", &known));
    // No vectors: the label says lexical only.
    let lex = ix.rank("how do I fold all hunks", None);
    let p = ix.pack(&lex, 700, &PackAdjust::default()).unwrap();
    let Attachment::Text { label, .. } = &p.attachment else {
        panic!()
    };
    assert!(label.ends_with(", lexical only)"), "{label}");
    // An included chunk replaces the lowest hits; an excluded one never
    // shows.
    let r = ix.rank("how do I fold all hunks", None);
    let first = ix.pack(&r, 700, &PackAdjust::default()).unwrap().chunks;
    let far = ix
        .chunks
        .iter()
        .position(|c| c.source == "docs/guides/profiles.md#Which profile is active")
        .unwrap();
    let with = ix
        .pack(
            &r,
            700,
            &PackAdjust {
                include: Some(far),
                exclude: vec![],
            },
        )
        .unwrap();
    assert!(with.chunks.contains(&far));
    assert_eq!(
        with.chunks[..with.chunks.len() - 1],
        first[..with.chunks.len() - 1]
    );
    assert!(with.tokens <= 700);
    let without = ix
        .pack(
            &r,
            700,
            &PackAdjust {
                include: None,
                exclude: vec![first[0]],
            },
        )
        .unwrap();
    assert!(!without.chunks.contains(&first[0]));
}

/// Plan test 4: a build without the addon tabs has no chunk naming one -
/// asked of the default build with the slim build's tab set, and of the
/// real build when it is the slim one.
#[test]
fn slim_corpus_drops_tabs_not_built() {
    let slim = |k: &str| matches!(k, "editor" | "git" | "files");
    let chunks = corpus_chunks_in(&HashMap::new(), &slim);
    assert!(!chunks.is_empty());
    for c in &chunks {
        for gone in [
            "HTTP tab",
            "Cloud tab",
            "Notes tab",
            "Settings tab",
            "DB view",
        ] {
            assert!(!c.heading.contains(gone), "{} names {gone}", c.heading);
        }
        for f in ["http.md", "cloud.md", "notes.md", "settings.md", "db.md"] {
            assert!(
                c.guide != Some(&*format!("docs/guides/{f}")),
                "{}",
                c.source
            );
        }
    }
    assert!(chunks.iter().any(|c| c.heading.starts_with("Git tab")));
    assert!(chunks.iter().any(|c| c.heading.starts_with("Explorer tab")));
    // The real build's corpus agrees with what it has.
    let real = corpus_chunks(&HashMap::new());
    for (title, key) in [
        ("HTTP tab", "http"),
        ("Cloud tab", "cloud"),
        ("Notes tab", "notes"),
        ("Settings tab", "settings"),
    ] {
        let named = real.iter().any(|c| c.heading.starts_with(title));
        assert_eq!(named, crate::app::tab_in_build(key), "{title}");
    }
    // The compact prompt lists only this build's tabs.
    let compact = compact_system_prompt();
    assert_eq!(
        compact.contains("- HTTP (h)"),
        crate::app::tab_in_build("http")
    );
    assert!(compact.contains("- Git (g)"));
}

/// Plan test 7 (the corpus half; kludge-agents' prompt tests show a
/// retrieved agent's system prompt is this text whatever the question):
/// the fixed prompt is one text for the process, never the question's,
/// and at most 1,800 estimated tokens.
#[test]
fn the_system_prompt_is_fixed_across_turns() {
    let a = compact_system_prompt();
    let b = compact_system_prompt();
    assert_eq!(a, b);
    let t = kludge_kg::est_tokens(&a);
    assert!(t <= 1800, "{t} tokens");
    assert!(a.starts_with(LOCAL_HELP_PROMPT));
    assert!(
        a.contains("`<leader> p` - Profile picker"),
        "the global keys"
    );
    assert!(!a.contains("## Git tab"), "never the whole reference");
}

#[test]
fn chunks_carry_their_sources_and_split_at_the_limits() {
    let chunks = corpus_chunks(&HashMap::new());
    for c in &chunks {
        if c.guide.is_none() {
            assert!(c.text.lines().count() <= MAX_BINDINGS, "{}", c.heading);
            assert_eq!(c.source, format!("ref:{}", c.heading));
        } else {
            assert!(c.source.starts_with("docs/guides/"), "{}", c.source);
            assert!(
                !c.heading.contains("# Client credentials"),
                "a fence's `#` is no heading"
            );
            assert!(
                !c.path.iter().any(|h| h.starts_with("Client credentials")),
                "{}",
                c.heading
            );
        }
        assert!(
            !c.heading.contains("(#"),
            "tab numbers stripped: {}",
            c.heading
        );
        assert!(c.part < c.parts);
    }
    let words: Vec<usize> = chunks
        .iter()
        .filter(|c| c.guide.is_some() && c.parts > 1)
        .map(|c| c.text.split_whitespace().count())
        .collect();
    assert!(!words.is_empty());
    // Split pieces stay near the limit (a long block alone may pass it).
    let near = words.iter().filter(|&&w| w <= CHUNK_WORDS + 60).count();
    assert!(near * 10 >= words.len() * 9, "{near} of {}", words.len());
    // The global keys are chunks too, marked as already in the prompt.
    assert!(
        chunks
            .iter()
            .any(|c| c.heading == "Global keys > Global" && c.in_system)
    );
    // A source resolves to every part of its section (the full corpus:
    // the slim build has no HTTP guide).
    let full = &corpus_chunks_in(&HashMap::new(), &|_| true);
    let parts = resolve_source(full, "docs/guides/http.md#Import").unwrap();
    assert!(parts.len() > 1, "the import section is long");
    assert!(
        parts
            .iter()
            .all(|&i| full[i].path.last().unwrap() == "Import")
    );
    assert_eq!(
        resolve_source(&chunks, "ref:Git tab > Git tab - Preview pane")
            .unwrap()
            .len(),
        1
    );
    assert!(resolve_source(&chunks, "ref:Global keys > Global").is_ok());
    assert!(resolve_source(&chunks, "docs/guides/nope.md#X").is_err());
    assert!(resolve_source(&chunks, "nowhere").is_err());
}

/// A live tab's sections replace its shipped ones.
#[test]
fn live_tab_help_wins_over_the_shipped_sections() {
    let mut live = HashMap::new();
    live.insert(
        "Git".to_string(),
        "### Git tab - custom commands\n- `X` - run my deploy script\n".to_string(),
    );
    let chunks = corpus_chunks(&live);
    let git: Vec<&Chunk> = chunks
        .iter()
        .filter(|c| c.guide.is_none() && c.heading.starts_with("Git tab >"))
        .collect();
    assert_eq!(git.len(), 1, "only the live sections");
    assert_eq!(git[0].heading, "Git tab > Git tab - custom commands");
    assert_ne!(
        corpus_sha(&chunks),
        corpus_sha(&corpus_chunks(&HashMap::new()))
    );
}

/// Counts embeds and the threads they ran on; `gate` holds them.
#[derive(Default)]
pub(crate) struct Counting {
    pub calls: AtomicU32,
    pub threads: Mutex<Vec<String>>,
    pub gate: Option<Arc<(Mutex<bool>, Condvar)>>,
}

impl Counting {
    pub(crate) fn gated() -> (Arc<Self>, Arc<(Mutex<bool>, Condvar)>) {
        let g = Arc::new((Mutex::new(false), Condvar::new()));
        (
            Arc::new(Self {
                gate: Some(g.clone()),
                ..Default::default()
            }),
            g,
        )
    }

    pub(crate) fn open(g: &Arc<(Mutex<bool>, Condvar)>) {
        *g.0.lock().unwrap() = true;
        g.1.notify_all();
    }
}

impl kludge_kg::Embedder for Counting {
    fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
        if let Some(g) = &self.gate {
            let open = g.0.lock().unwrap();
            let _ =
                g.1.wait_timeout_while(open, Duration::from_secs(60), |o| !*o);
        }
        self.calls.fetch_add(1, Ordering::Relaxed);
        let name = std::thread::current().name().unwrap_or("?").to_string();
        self.threads.lock().unwrap().push(name);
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
}

/// Wait (60 s hang-catcher, never the assertion) until `ready`.
pub(crate) fn wait_for(mut ready: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        if ready() {
            return true;
        }
        std::thread::yield_now();
    }
    ready()
}

fn store(tag: &str) -> Arc<dyn KvStore> {
    let dir = crate::search::test_dir(tag);
    Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap())
}

/// Plan test 8 (the slot half; the `Services` half is in
/// `app_local_chat_tests`): built on first use, the vectors cached in
/// `chat/help_vectors` and read back by a new slot over the same store
/// without embedding, and a changed corpus re-embedded - only the chunks
/// that changed.
#[test]
fn help_index_builds_lazily_and_caches_vectors() {
    let kv = store("help-cache");
    let emb = Arc::new(Counting::default());
    let slot = HelpSlot::new(Some(kv.clone()), emb.clone(), "hash:test".into());
    assert!(!slot.is_built(), "nothing at start");
    assert_eq!(emb.calls.load(Ordering::Relaxed), 0);
    let ix = slot.index();
    assert!(slot.is_built());
    assert!(
        wait_for(|| ix.vectors().is_some()),
        "embedded on its thread"
    );
    let n = ix.chunks.len() as u32;
    assert_eq!(emb.calls.load(Ordering::Relaxed), n);
    assert!(
        emb.threads
            .lock()
            .unwrap()
            .iter()
            .all(|t| t == "kludge-help-index")
    );
    let key = format!("{}:hash:test", ix.sha);
    assert!(kv.get(VECTORS_TABLE, key.as_bytes()).unwrap().is_some());
    // The same corpus again in this slot: the same index.
    assert!(Arc::ptr_eq(&slot.index(), &ix));
    assert_eq!(slot.build_count(), 1);

    // A second slot (a restart) over the same store: loaded, not embedded.
    let emb2 = Arc::new(Counting::default());
    let slot2 = HelpSlot::new(Some(kv.clone()), emb2.clone(), "hash:test".into());
    let ix2 = slot2.index();
    assert!(ix2.vectors().is_some(), "read back at once");
    assert_eq!(emb2.calls.load(Ordering::Relaxed), 0);
    assert_eq!(ix2.vectors(), ix.vectors());
    // Another model: its own key, embedded afresh.
    let emb3 = Arc::new(Counting::default());
    let slot3 = HelpSlot::new(Some(kv.clone()), emb3.clone(), "hash:other".into());
    let ix3 = slot3.index();
    assert!(wait_for(|| ix3.vectors().is_some()));
    assert_eq!(emb3.calls.load(Ordering::Relaxed), n);

    // A changed corpus (a live tab differs): a new hash, re-embedded -
    // only what changed.
    let mut live = HashMap::new();
    live.insert(
        "Git".to_string(),
        "### Git tab - custom commands\n- `X` - run my deploy script\n".to_string(),
    );
    slot2.set_live(&live);
    let ix4 = slot2.index();
    assert_ne!(ix4.sha, ix2.sha);
    assert!(wait_for(|| ix4.vectors().is_some()));
    let changed = emb2.calls.load(Ordering::Relaxed);
    assert!(
        changed >= 1 && changed < n / 2,
        "{changed} of {n} re-embedded"
    );
    assert!(
        kv.get(VECTORS_TABLE, format!("{}:hash:test", ix4.sha).as_bytes())
            .unwrap()
            .is_some()
    );
    // The same live text again (another session building the same tab):
    // nothing rebuilt.
    slot2.set_live(&live);
    assert!(Arc::ptr_eq(&slot2.index(), &ix4));
}

/// Plan test 9: with the embedder held, a turn still gets excerpts -
/// BM25 alone, and the label says so; once the vectors land, fused.
#[test]
fn a_turn_mid_build_is_lexical_only() {
    let (emb, gate) = Counting::gated();
    let slot = HelpSlot::new(None, emb.clone(), "hash:gated".into());
    let att = slot
        .excerpts("how do I fold all hunks", None, 700)
        .expect("excerpts");
    let Attachment::Text { label, body } = &att else {
        panic!()
    };
    assert!(label.ends_with(", lexical only)"), "{label}");
    assert!(body.contains("zM"), "{body}");
    assert_eq!(emb.calls.load(Ordering::Relaxed), 0, "nothing embedded yet");
    Counting::open(&gate);
    let ix = slot.index();
    assert!(wait_for(|| ix.vectors().is_some()));
    let att = slot
        .excerpts("how do I fold all hunks", None, 700)
        .expect("excerpts");
    let Attachment::Text { label, .. } = &att else {
        panic!()
    };
    assert!(!label.contains("lexical only"), "{label}");
    // The query itself was embedded on this (the caller's) thread.
    assert_eq!(
        emb.threads.lock().unwrap().last().map(String::as_str),
        std::thread::current().name()
    );
}

#[test]
fn vector_blobs_round_trip() {
    let v = vec![vec![0.5f32, -1.0, 2.25], vec![0.0, 1.0, 3.5]];
    assert_eq!(decode_vectors(&encode_vectors(&v)).unwrap(), v);
    assert!(decode_vectors(b"KHV1").is_none());
    assert!(decode_vectors(&encode_vectors(&v)[..20]).is_none());
}

/// PROBE: the corpus's size and the rankings of a few questions.
/// `cargo test -p kludge-core --bin kludge probe_help_corpus -- --ignored --nocapture`
#[test]
#[ignore]
fn probe_help_corpus() {
    let ix = hashed_index();
    let refs = ix.chunks.iter().filter(|c| c.guide.is_none()).count();
    eprintln!(
        "chunks: {} ({refs} key-table, {} guide)",
        ix.chunks.len(),
        ix.chunks.len() - refs
    );
    let compact = compact_system_prompt();
    eprintln!(
        "compact prompt: {} chars, ~{} tokens",
        compact.chars().count(),
        kludge_kg::est_tokens(&compact)
    );
    for q in [
        "how do I fold all hunks",
        "copy a PR url",
        "import a postman collection",
        "switch profile",
        "end a session",
        "write unit tests for this",
        "what does this function do",
    ] {
        let qv = kludge_kg::HashEmbedder::vector(q);
        let r = ix.rank(q, Some(&qv));
        eprintln!("{q:?}: relevance {:.2}", r.relevance);
        for &i in r.order.iter().take(5) {
            eprintln!("    {} [{}]", ix.chunks[i].heading, ix.chunks[i].part);
        }
    }
}
