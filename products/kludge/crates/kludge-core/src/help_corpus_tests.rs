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
    hashed(HelpIndex::new(corpus_chunks(&HashMap::new())))
}

/// `ix` with the hash embedder's vectors in (every chunk and question).
fn hashed(ix: HelpIndex) -> HelpIndex {
    let v: Vec<Vec<f32>> = ix
        .embed_texts()
        .iter()
        .map(|t| kludge_kg::HashEmbedder::vector(t))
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

/// The first `n` sections of `q`'s excerpts at 700 tokens over `ix` (hash
/// embedder vectors): heading, source and the whole section's text.
fn top_sections(ix: &HelpIndex, q: &str, n: usize) -> Vec<(String, String, String)> {
    let qv = kludge_kg::HashEmbedder::vector(q);
    let p = ix
        .excerpts(q, Some(&qv), false, 700, &PackAdjust::default())
        .expect("excerpts");
    let mut out: Vec<(String, String, String)> = Vec::new();
    for &i in &p.chunks {
        let c = &ix.chunks[i];
        if out.len() >= n
            || out
                .iter()
                .any(|(h, s, _)| *h == c.heading && *s == c.source)
        {
            continue;
        }
        let parts = resolve_source(&ix.chunks, &c.source).unwrap();
        let text: Vec<&str> = parts.iter().map(|&j| ix.chunks[j].text.as_str()).collect();
        out.push((c.heading.clone(), c.source.clone(), text.join("\n")));
    }
    out
}

/// Plan test 5: each question has the section that answers it among the
/// first five sections of its excerpts (`kludge_kg::HashEmbedder` vectors,
/// no model). help-accuracy: sections, not chunks - a section is several
/// small chunks now and the excerpts hold one part of each, twelve at
/// most; 6.3 asked the top three chunks. The real embedders' numbers are
/// `slm recall`'s.
// Its HTTP question needs the HTTP guide in the build.
#[cfg(feature = "tab-http")]
#[test]
fn retrieval_finds_the_key() {
    let ix = hashed_index();
    type Want = fn(&str, &str, &str) -> bool;
    let cases: [(&str, &str, Want); 5] = [
        (
            "how do I fold all hunks",
            "the Git preview's `zM`",
            |h, _, t| h.starts_with("Git tab") && t.contains("zM"),
        ),
        (
            "copy a PR url",
            "the Git PR create flow (its URL copied)",
            |h, _, t| h.starts_with("Git tab") && t.contains("PR") && t.contains("URL"),
        ),
        (
            "import a postman collection",
            "docs/guides/http.md#Import",
            |_, s, _| s == "docs/guides/http.md#Import",
        ),
        ("switch profile", "`<leader> p`", |_, _, t| {
            t.contains("`<leader> p`")
        }),
        ("end a session", "the quit confirm", |_, _, t| {
            t.contains("ends this session") || t.contains("end this session?")
        }),
    ];
    let mut report = String::new();
    let mut ok = true;
    for (q, what, want) in cases {
        let got = top_sections(&ix, q, 5);
        let hit = got.iter().position(|(h, s, t)| want(h, s, t));
        ok &= hit.is_some();
        report.push_str(&format!(
            "{q:?} -> {what}: {}\n",
            hit.map_or("MISSED".into(), |i| format!("#{}", i + 1))
        ));
        for (h, s, _) in &got {
            report.push_str(&format!("    {h} ({s})\n"));
        }
    }
    eprintln!("{report}");
    assert!(ok, "{report}");
}

/// Plan test 6: the excerpts never pass the budget by estimate, a chunk
/// is never cut, and a generic question about an attached selection gets
/// none (help-accuracy design 2; 6.3's relevance floor is gone).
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
    // Generic words about an attached selection: nothing, whatever the
    // budget; and a question with no word at all, attached or not.
    for q in [
        "write unit tests for this",
        "what does this function do",
        "refactor this",
        "",
    ] {
        let qv = kludge_kg::HashEmbedder::vector(q);
        let r = ix.rank_for(q, Some(&qv), true);
        assert!(r.skip, "{q}");
        assert!(ix.pack(&r, 5000, &PackAdjust::default()).is_none(), "{q}");
    }
    assert!(ix.rank_for("", None, false).skip);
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
    // The included chunk takes room from the lower hits: the best one
    // stays first (a hit too big for what is left is skipped and a
    // smaller one after it may still fit).
    assert_eq!(with.chunks[0], first[0]);
    assert_eq!(with.chunks.last(), Some(&far));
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

/// Help design 7: the local session finds a turn's excerpts by the
/// attachment's label and splits them at their `--- <section> (<source>)
/// ---` headers (`kludge_agents::local::excerpt_sections`, which cannot
/// see this module). Over real packed turns of the shipped corpus, the
/// label is the shared one and the split gives the packed chunks back,
/// whole and in order, the intro left out.
#[test]
fn the_local_split_gives_the_packed_excerpts_back_in_order() {
    use kludge_agents::local::{excerpt_sections, is_help_excerpts};
    let ix = hashed_index();
    let mut checked = 0;
    for q in [
        "how do I fold all hunks",
        "import a postman collection",
        "switch profile",
        "how do I stage one line in the review view",
        "open the session switcher",
    ] {
        for budget in [400, 700, 2000] {
            let qv = kludge_kg::HashEmbedder::vector(q);
            let r = ix.rank(q, Some(&qv));
            let Some(p) = ix.pack(&r, budget, &PackAdjust::default()) else {
                continue;
            };
            let Attachment::Text { label, body } = &p.attachment else {
                panic!("a text attachment")
            };
            assert!(is_help_excerpts(label), "{label}");
            let got = excerpt_sections(body);
            let want: Vec<String> = p
                .chunks
                .iter()
                .map(|&i| ix.chunks[i].excerpt().trim_end().to_string())
                .collect();
            assert_eq!(got, want, "{q} at {budget}");
            assert!(
                !got.iter().any(|s| s.contains(EXCERPT_INTRO.trim())),
                "{q}: the intro kept"
            );
            checked += 1;
        }
    }
    assert!(checked >= 10, "only {checked} packed turns");
    // A label that is not the excerpts' is not taken for them.
    assert!(!is_help_excerpts("RAG (3 hits)"));
    assert!(!is_help_excerpts("kludge references"));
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
    assert!(chunks.iter().any(|c| c.heading.starts_with("Files tab")));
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
            assert!(
                c.questions.iter().all(|q| !c.text.contains(q.as_str())),
                "questions are retrieval text, not the chunk's"
            );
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
    // The Git preview's bindings, in parts of `MAX_BINDINGS`.
    let lines = reference_sections(HELP_REFERENCE)
        .into_iter()
        .find(|s| s.title == "Git - Preview pane")
        .unwrap()
        .lines
        .len();
    let preview = resolve_source(&chunks, "ref:Git tab > Git - Preview pane").unwrap();
    assert_eq!(preview.len(), lines.div_ceil(MAX_BINDINGS));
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
        "### Git - custom commands\n- `X` - run my deploy script\n".to_string(),
    );
    let chunks = corpus_chunks(&live);
    let git: Vec<&Chunk> = chunks
        .iter()
        .filter(|c| c.guide.is_none() && c.heading.starts_with("Git tab >"))
        .collect();
    assert_eq!(git.len(), 1, "only the live sections");
    assert_eq!(git[0].heading, "Git tab > Git - custom commands");
    assert_ne!(
        corpus_sha(&chunks),
        corpus_sha(&corpus_chunks(&HashMap::new()))
    );
}

// ------------------------------------------------ [[chat.help_docs]]

/// A fixture tool's guide: a `Panes` section kludge's own docs don't have
/// in those words.
pub(crate) const PLY_GUIDE: &str = "# User guide\n\n\
Ply's panes and tabs.\n\n\
## Panes\n\n\
Split a pane side by side with `ctrl+b %`, stacked with `ctrl+b \"`. \
Close a pane with `ctrl+b x`; move between panes with the arrow keys.\n\n\
## Tabs\n\n\
Open a tab with `ctrl+b c`.\n";

/// A temp dir holding a fixture tool `ply`: `README.md` and `docs/` with
/// the guide, a CHANGELOG, a CLAUDE.md, a dot-file and a text file (all
/// four skipped). Its `[[chat.help_docs]]` table lists the README and the
/// docs dir.
pub(crate) fn ply_tool(tag: &str) -> (std::path::PathBuf, kludge_config::HelpDocs) {
    let dir = crate::search::test_dir(tag);
    std::fs::create_dir_all(dir.join("docs")).unwrap();
    std::fs::write(
        dir.join("README.md"),
        "# Ply\n\nPly is a terminal emulator.\n\n## Install\n\nRun `make install`.\n",
    )
    .unwrap();
    std::fs::write(dir.join("docs/USER_GUIDE.md"), PLY_GUIDE).unwrap();
    for (f, t) in [
        (
            "CHANGELOG.md",
            "# Changelog\n\n## 1.0\n\nchangelog-only-word\n",
        ),
        ("CLAUDE.md", "# Agents\n\nclaude-only-word\n"),
        (".draft.md", "# Draft\n\ndotfile-only-word\n"),
        ("notes.txt", "txt-only-word\n"),
    ] {
        std::fs::write(dir.join("docs").join(f), t).unwrap();
    }
    let docs = kludge_config::HelpDocs {
        name: "ply".into(),
        about: "a terminal emulator".into(),
        docs: vec![
            dir.join("README.md").display().to_string(),
            dir.join("docs").display().to_string(),
        ],
    };
    (dir, docs)
}

/// Plan test 2: the tool's chunks are headed `<tool> > <title> > ...` and
/// sourced `<tool>:<path>#<heading>`; CHANGELOG / CLAUDE.md / dot-files
/// are skipped; a 300 KB file is skipped and counted; the 1 MB cap is
/// counted.
#[test]
fn tool_chunks_carry_the_tool_name() {
    let (dir, ply) = ply_tool("tool-chunks");
    std::fs::write(
        dir.join("docs/BIG.md"),
        "# Big\n\n".to_string() + &"word ".repeat(60_000),
    )
    .unwrap();
    let mut reader = DocsReader::default();
    let read = reader.read(std::slice::from_ref(&ply));
    assert_eq!(read.fresh, 2, "the README and the guide");
    let rels: Vec<&str> = read.tools[0]
        .files
        .iter()
        .map(|(r, _)| r.as_str())
        .collect();
    assert_eq!(rels, ["README.md", "docs/USER_GUIDE.md"]);
    assert_eq!(
        read.counts[0],
        ToolCount {
            name: "ply".into(),
            files: 2,
            oversized: 1,
            ..Default::default()
        }
    );
    assert_eq!(
        docs_status_line(&read.counts),
        "help docs: ply 2 files (1 over 256 KB)"
    );
    assert_eq!(read.problems.len(), 1, "{:?}", read.problems);
    assert!(
        read.problems[0].starts_with("help docs: ply: "),
        "{:?}",
        read.problems
    );
    assert!(read.problems[0].contains("BIG.md"), "{:?}", read.problems);

    let chunks = tool_chunks(&read.tools);
    assert!(!chunks.is_empty());
    for c in &chunks {
        assert!(c.heading.starts_with("ply > "), "{}", c.heading);
        assert!(c.source.starts_with("ply:"), "{}", c.source);
        assert!(c.guide.is_none() && !c.in_system);
        for w in ["changelog-only", "claude-only", "dotfile-only", "txt-only"] {
            assert!(!c.text.contains(w), "{w} was taken: {}", c.source);
        }
    }
    let panes = chunks
        .iter()
        .find(|c| c.heading == "ply > User guide > Panes")
        .expect("the Panes section");
    assert_eq!(panes.source, "ply:docs/USER_GUIDE.md#Panes");
    assert!(panes.text.contains("`ctrl+b %`"));
    assert!(
        panes
            .excerpt()
            .starts_with("--- ply > User guide > Panes (ply: docs/USER_GUIDE.md) ---\n")
    );
    // Every heading path starts with the doc's title; a file with no
    // `# title` is titled by its name.
    assert!(chunks.iter().any(|c| c.heading == "ply > Ply"));
    assert!(chunks.iter().any(|c| c.heading == "ply > Ply > Install"));
    let mut untitled = Vec::new();
    tool_doc_chunks("ply", "docs/FAQ.md", "## Why\n\nBecause.\n", &mut untitled);
    assert_eq!(untitled[0].heading, "ply > FAQ > Why");
    assert_eq!(untitled[0].source, "ply:docs/FAQ.md#Why");
    // The source resolves (all parts) against the tool chunks.
    assert_eq!(
        resolve_source(&chunks, "ply:docs/USER_GUIDE.md#Panes")
            .unwrap()
            .len(),
        1
    );
    let e = resolve_source(&chunks, "ply:docs/USER_GUIDE.md#Nope").unwrap_err();
    assert!(e.contains("`ply` docs"), "{e}");
    assert_eq!(tool_of_source("ply:docs/x.md#Y"), Some("ply"));
    assert_eq!(tool_of_source("docs/guides/git.md#Y"), None);
    assert_eq!(tool_of_source("ref:Git tab > X#Y"), None);

    // The 1 MB cap: five 230 KB files - four taken, the fifth counted.
    let capped_dir = crate::search::test_dir("tool-capped");
    for i in 0..5 {
        std::fs::write(
            capped_dir.join(format!("part{i}.md")),
            format!("# Part {i}\n\n") + &"filler ".repeat(230 * 1024 / 7),
        )
        .unwrap();
    }
    let capped = kludge_config::HelpDocs {
        name: "cap".into(),
        about: String::new(),
        docs: vec![capped_dir.display().to_string()],
    };
    let read = DocsReader::default().read(&[capped]);
    assert_eq!(read.counts[0].files, 4);
    assert_eq!(read.counts[0].capped, 1);
    assert_eq!(read.tools[0].files.len(), 4);
    assert_eq!(
        read.tools[0].files[0].0, "part0.md",
        "a dir entry's files sit at its root"
    );
    assert_eq!(
        docs_status_line(&read.counts),
        "help docs: cap 4 files (1 past the 1 MB cap)"
    );
    let total: usize = read.tools[0].files.iter().map(|(_, t)| t.len()).sum();
    assert!(total as u64 <= MAX_TOOL_BYTES, "{total}");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&capped_dir);
}

/// Plan test 3: with a tool whose docs have a `Panes` section, "how do I
/// split a pane in <tool>" ranks the tool's chunk first; without the
/// tool's name, kludge's own best chunk for the question stays in the
/// top three.
#[test]
fn retrieval_prefers_the_named_tool() {
    let (dir, ply) = ply_tool("tool-rank");
    let read = DocsReader::default().read(&[ply]);
    let mut chunks = corpus_chunks(&HashMap::new());
    let kludge_n = chunks.len();
    chunks.extend(tool_chunks(&read.tools));
    let ix = hashed(HelpIndex::with_tools(chunks, &["ply".to_string()]));
    let kludge_only = hashed(HelpIndex::with_tools(corpus_chunks(&HashMap::new()), &[]));

    let named = top_chunks(&ix, "how do I split a pane in ply", 3);
    assert_eq!(
        named[0].heading,
        "ply > User guide > Panes",
        "{:?}",
        named.iter().map(|c| &c.heading).collect::<Vec<_>>()
    );
    // The excerpts say whose docs they come from.
    let p = ix
        .excerpts(
            "how do I split a pane in ply",
            None,
            false,
            700,
            &PackAdjust::default(),
        )
        .unwrap();
    let Attachment::Text { body, .. } = &p.attachment else {
        panic!()
    };
    assert!(body.starts_with(&excerpt_intro(&["ply".into()])), "{body}");
    assert!(body.contains("from the docs of ply"), "{body}");
    assert!(body.contains("--- ply > User guide > Panes (ply: docs/USER_GUIDE.md) ---"));

    // No tool named: kludge's own answer is still near the top.
    let q = "how do I split a pane";
    let own = top_chunks(&kludge_only, q, 1)[0].clone();
    let low = format!("{} {}", own.heading, own.text).to_lowercase();
    assert!(
        low.contains("split") || low.contains("pane"),
        "{}",
        own.heading
    );
    let top = top_chunks(&ix, q, 3);
    let report: Vec<String> = top
        .iter()
        .map(|c| format!("{} ({})", c.heading, c.source))
        .collect();
    assert!(
        top.iter()
            .any(|c| c.source == own.source && c.text == own.text),
        "kludge's {} fell out: {report:?}",
        own.heading
    );
    assert!(ix.chunks[..kludge_n].iter().all(|c| c.tool.is_none()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Plan test 4: a rewritten doc is in the next index; an unchanged file
/// is not read again (the slot's read counter).
#[test]
fn an_edited_doc_is_in_the_next_turn() {
    let (dir, ply) = ply_tool("tool-edit");
    let slot = HelpSlot::new(None, Arc::new(kludge_kg::HashEmbedder), "hash:edit".into());
    slot.set_help_docs(std::slice::from_ref(&ply));
    assert_eq!(slot.read_count(), 0, "set_help_docs reads nothing");
    let ix = slot.index();
    assert_eq!(slot.read_count(), 2);
    assert!(ix.chunks.iter().any(|c| c.text.contains("`ctrl+b %`")));
    // Nothing changed: the same index, nothing read.
    assert!(Arc::ptr_eq(&slot.index(), &ix));
    assert_eq!(slot.read_count(), 2);
    // The guide rewritten (its size changes): read again, alone.
    std::fs::write(
        dir.join("docs/USER_GUIDE.md"),
        PLY_GUIDE.replace("`ctrl+b %`", "`ctrl+b |` (it moved in 2.0)"),
    )
    .unwrap();
    let ix2 = slot.index();
    assert_eq!(slot.read_count(), 3, "only the edited file");
    assert!(!Arc::ptr_eq(&ix2, &ix));
    assert_ne!(ix2.sha, ix.sha);
    assert!(
        ix2.chunks
            .iter()
            .any(|c| c.text.contains("`ctrl+b |` (it moved in 2.0)"))
    );
    assert!(!ix2.chunks.iter().any(|c| c.text.contains("`ctrl+b %`")));
    let (p, _) = slot
        .excerpts("how do I split a pane in ply", None, false, 700)
        .unwrap();
    let Attachment::Text { body, .. } = &p.attachment else {
        panic!()
    };
    assert!(body.contains("it moved in 2.0"), "{body}");
    // The tools taken out of the config: kludge's corpus alone again.
    slot.set_help_docs(&[]);
    let ix3 = slot.index();
    assert!(ix3.chunks.iter().all(|c| c.tool.is_none()));
    assert_eq!(ix3.sha, corpus_sha(&corpus_chunks(&HashMap::new())));
    assert_eq!(slot.docs_status(), None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Plan test 5: with no `[[chat.help_docs]]` the fixed prompt is 6.3's,
/// byte for byte (the golden file is 6.3's `compact_system_prompt()` in
/// the default build); with two tools it names them after the first
/// paragraph, the same text every time.
#[test]
fn the_system_prompt_names_the_tools_and_is_6_3_without_them() {
    let none = compact_system_prompt_for(&[]);
    assert_eq!(none, compact_system_prompt());
    #[cfg(all(
        feature = "tab-http",
        feature = "tab-cloud",
        feature = "tab-notes",
        feature = "tab-settings"
    ))]
    assert_eq!(
        none,
        include_str!("golden/compact_system_prompt_6_3.txt"),
        "the 6.3 prompt, byte for byte"
    );
    assert!(none.starts_with(LOCAL_HELP_PROMPT));
    assert!(!none.contains("You also answer"));

    let tool = |name: &str, about: &str| kludge_config::HelpDocs {
        name: name.into(),
        about: about.into(),
        docs: vec!["/nonexistent/x.md".into()],
    };
    let two = [tool("ply", "a terminal emulator"), tool("ermine", "")];
    let a = compact_system_prompt_for(&two);
    let b = compact_system_prompt_for(&two);
    assert_eq!(a, b, "one text for one list");
    let (first, rest) = none.split_once("\n\n").unwrap();
    assert_eq!(
        a,
        format!(
            "{first}\n\nYou also answer questions about these tools, from the excerpts only: ply (a \
terminal emulator); ermine. When a question names one of them, never answer with kludge's \
keys.\n\n{rest}"
        )
    );
    assert!(kludge_kg::est_tokens(&a) <= 1800);
    // Another list, another text; the first is unchanged.
    let one = compact_system_prompt_for(&two[..1]);
    assert_ne!(one, a);
    assert_eq!(compact_system_prompt_for(&two), a);
}

/// Plan test 6: a listed file that is missing is counted in the status
/// line; the corpus builds from the rest.
#[test]
fn a_missing_doc_is_counted_not_fatal() {
    let (dir, mut ply) = ply_tool("tool-missing");
    ply.docs
        .push(dir.join("docs/GONE.md").display().to_string());
    let slot = HelpSlot::new(
        None,
        Arc::new(kludge_kg::HashEmbedder),
        "hash:missing".into(),
    );
    assert_eq!(slot.docs_status(), None, "no tools: no line");
    slot.set_help_docs(&[ply]);
    assert_eq!(
        slot.docs_status().as_deref(),
        Some("help docs: not read yet")
    );
    let ix = slot.index();
    assert!(
        ix.chunks
            .iter()
            .any(|c| c.heading == "ply > User guide > Panes")
    );
    assert!(ix.chunks.iter().any(|c| c.heading.starts_with("Git tab")));
    assert_eq!(
        slot.docs_status().as_deref(),
        Some("help docs: ply 2 files (1 missing)")
    );
    // The README removed: counted, and the guide's source does not move
    // (the docs root comes from the entries, not from what exists).
    std::fs::remove_file(dir.join("README.md")).unwrap();
    let ix = slot.index();
    assert!(
        ix.chunks
            .iter()
            .any(|c| c.source == "ply:docs/USER_GUIDE.md#Panes")
    );
    assert_eq!(
        slot.docs_status().as_deref(),
        Some("help docs: ply 1 file (2 missing)")
    );
    // A whole tool missing still builds kludge's corpus.
    let gone = kludge_config::HelpDocs {
        name: "gone".into(),
        about: String::new(),
        docs: vec![dir.join("nowhere").display().to_string()],
    };
    slot.set_help_docs(&[gone]);
    let ix = slot.index();
    assert!(ix.chunks.iter().all(|c| c.tool.is_none()));
    assert_eq!(
        slot.docs_status().as_deref(),
        Some("help docs: gone 0 files (1 missing)")
    );
    let _ = std::fs::remove_dir_all(&dir);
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
    // Every chunk and every question of the index, once.
    let n = ix.embed_texts().len() as u32;
    assert!(
        n as usize > ix.chunks.len(),
        "the question index is embedded too"
    );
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
        "### Git - custom commands\n- `X` - run my deploy script\n".to_string(),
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
    let (p, _) = slot
        .excerpts("how do I fold all hunks", None, false, 700)
        .expect("excerpts");
    let Attachment::Text { label, body } = &p.attachment else {
        panic!()
    };
    assert!(label.ends_with(", lexical only)"), "{label}");
    assert!(body.contains("zM"), "{body}");
    assert_eq!(emb.calls.load(Ordering::Relaxed), 0, "nothing embedded yet");
    Counting::open(&gate);
    let ix = slot.index();
    assert!(wait_for(|| ix.vectors().is_some()));
    let (p, _) = slot
        .excerpts("how do I fold all hunks", None, false, 700)
        .expect("excerpts");
    let Attachment::Text { label, .. } = &p.attachment else {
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

/// help-accuracy test 2: a turn routed to a help agent is a help question
/// - "go to definition" and "make the database file smaller" (6.3's floor
/// judged both generic) get excerpts, with or without an attachment;
/// only general programming words about an attached selection get none.
#[test]
fn a_help_question_always_gets_excerpts() {
    let ix = hashed_index();
    for q in [
        "whats the key for go to definition",
        "how do i make the database file smaller",
    ] {
        let qv = kludge_kg::HashEmbedder::vector(q);
        for with_context in [false, true] {
            assert!(
                ix.excerpts(q, Some(&qv), with_context, 700, &PackAdjust::default())
                    .is_some(),
                "{q} (attached: {with_context})"
            );
        }
        // Lexical only too (the vectors not in yet).
        assert!(
            ix.excerpts(q, None, false, 700, &PackAdjust::default())
                .is_some(),
            "{q}, lexical"
        );
    }
    let q = "write unit tests for this";
    let qv = kludge_kg::HashEmbedder::vector(q);
    assert!(
        ix.excerpts(q, Some(&qv), true, 700, &PackAdjust::default())
            .is_none(),
        "a selection's tests: no excerpt"
    );
    // Nothing attached: the help agent was asked, so it answers from
    // kludge's docs.
    assert!(
        ix.excerpts(q, Some(&qv), false, 700, &PackAdjust::default())
            .is_some()
    );
    // 6.3's floor, kept as a tunable, still drops the generic ones.
    let old = HelpIndex::with_params(
        corpus_chunks(&HashMap::new()),
        &[],
        RetrievalParams {
            floor: 0.3,
            ..RetrievalParams::default()
        },
    );
    assert!(
        old.excerpts(q, None, false, 700, &PackAdjust::default())
            .is_none()
    );
}

/// A three-section fixture corpus (a tool's markdown, so the sources are
/// `fx:guide.md#<heading>`).
pub(crate) fn fixture_chunks() -> Vec<Chunk> {
    let md = "# Guide\n\n## Sending\n\nPress `Enter` in the URL bar to send the request.\n\n\
## Branches\n\nRename a branch with `r` in the branches pane; delete a branch with `d`.\n\n\
## Folding\n\nFold all hunks with `zM`, open them with `zR`.\n";
    let mut out = Vec::new();
    tool_doc_chunks("fx", "guide.md", md, &mut out);
    out
}

/// help-accuracy test 3: a query sharing no word with a section's text
/// but matching one of its questions ranks that section first - lexical
/// only, and with vectors.
#[test]
fn questions_lift_their_section() {
    let mut chunks = fixture_chunks();
    let q = "how do i fire off a call";
    let sending = resolve_source(&chunks, "fx:guide.md#Sending").unwrap()[0];
    // Without the question: nothing in common.
    let bare = HelpIndex::new(chunks.clone());
    assert!(bare.rank(q, None).order.first() != Some(&sending));
    chunks[sending]
        .questions
        .push("fire off a call to the api".into());
    let ix = HelpIndex::new(chunks);
    assert_eq!(ix.rank(q, None).order.first(), Some(&sending), "lexical");
    let ix = hashed(ix);
    assert_eq!(ix.embed_texts().len(), ix.chunks.len() + 1);
    let qv = kludge_kg::HashEmbedder::vector(q);
    let r = ix.rank(q, Some(&qv));
    assert!(r.semantic);
    assert_eq!(r.order.first(), Some(&sending), "with vectors");
    // The question is retrieval text: the excerpt is the section's own.
    let p = ix.pack(&r, 700, &PackAdjust::default()).unwrap();
    let Attachment::Text { body, .. } = &p.attachment else {
        panic!()
    };
    assert!(body.contains("Press `Enter` in the URL bar"), "{body}");
    assert!(!body.contains("fire off"), "{body}");
    // The shipped corpus attaches the question index: a part of a long
    // section holds the questions that share its words.
    let full = corpus_chunks_in(&HashMap::new(), &|_| true);
    let sections: std::collections::BTreeSet<&str> = full
        .iter()
        .filter(|c| !c.questions.is_empty())
        .map(|c| c.source.as_str())
        .collect();
    let lines: std::collections::BTreeSet<String> = question_lines(true, false)
        .into_iter()
        .map(|(src, _)| src)
        .collect();
    assert!(
        sections.len() >= lines.len(),
        "every queries line has its section"
    );
    let attached: usize = full.iter().map(|c| c.questions.len()).sum();
    assert!(
        attached >= question_lines(true, true).len() * 9 / 10,
        "{attached}"
    );
}

/// help-accuracy test 5: the corpus hash covers the questions, so a
/// changed question moves it (the cached vectors rebuild by themselves).
#[test]
fn the_corpus_hash_moves_with_the_queries() {
    let shipped = corpus_chunks(&HashMap::new());
    let sha = corpus_sha(&shipped);
    let mut changed = shipped.clone();
    let i = changed
        .iter()
        .position(|c| !c.questions.is_empty())
        .expect("a chunk with questions");
    changed[i].questions[0].push_str(" please");
    assert_ne!(corpus_sha(&changed), sha);
    // And without the question index at all.
    let none = corpus_chunks_with(
        &HashMap::new(),
        &|_| true,
        &RetrievalParams {
            queries: false,
            guide_questions: false,
            ..RetrievalParams::default()
        },
    );
    assert!(none.iter().all(|c| c.questions.is_empty()));
    assert_ne!(
        corpus_sha(&none),
        corpus_sha(&corpus_chunks_in(&HashMap::new(), &|_| true))
    );
}

/// The sources line: the packed sections best first, each once, at most
/// three, ASCII.
#[test]
fn the_sources_line_names_sections_once() {
    let ix = hashed_index();
    let q = "how do I fold all hunks";
    let qv = kludge_kg::HashEmbedder::vector(q);
    let p = ix
        .excerpts(q, Some(&qv), false, 700, &PackAdjust::default())
        .unwrap();
    let line = sources_line(&ix.chunks, &p.chunks).unwrap();
    assert!(line.starts_with("sources: "), "{line}");
    assert!(line.is_ascii(), "{line}");
    let first = &ix.chunks[p.chunks[0]];
    let named = line.trim_start_matches("sources: ");
    assert!((1..=MAX_SOURCES).contains(&source_count(&line)), "{line}");
    // A part twice is one name.
    let twice = [p.chunks[0], p.chunks[0]];
    assert_eq!(source_count(&sources_line(&ix.chunks, &twice).unwrap()), 1);
    assert!(
        named.contains(first.path.last().unwrap().as_str()) || named.contains(&first.heading),
        "best first: {line}"
    );
    assert!(sources_line(&ix.chunks, &[]).is_none());
    let reference = ix
        .chunks
        .iter()
        .position(|c| c.heading == "Git tab > Git - Preview pane")
        .unwrap();
    assert_eq!(
        sources_line(&ix.chunks, &[reference]).unwrap(),
        "sources: Git - Preview pane (key reference)"
    );
}

/// How many kludge sections a sources line names (each ends in where it
/// is: `(key reference)` or `(docs/guides/...)`).
pub(crate) fn source_count(line: &str) -> usize {
    line.matches(" (key reference)").count() + line.matches(" (docs/guides/").count()
}
