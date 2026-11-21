//! The chat's help corpus for `help = "retrieved"` agents (the local
//! model): what a turn retrieves from instead of carrying the whole key
//! reference (docs/plans/local-chat.md, decisions 1-5).
//!
//! - **The corpus** is shipped in the binary: the key reference
//!   (`docs/guides/keys.md`, generated and checked by
//!   `app::help_reference_tests::keys_md_is_current`) and the user
//!   guides (`docs/guides/*.md`, keys.md not among them). Sections of tabs this build lacks are
//!   dropped (`app::tab_in_build`); a tab some session has built replaces
//!   its shipped sections with the live ones (`Services::tab_help`), so a
//!   user's `[git] commands` show up once the Git tab is built.
//! - **Chunks:** one per `### section` of a tab's keys (25 bindings at
//!   most, headed `<tab> tab > <section>`), one per guide heading (about
//!   180 words at most, headed `<guide title> > <heading path>`). Every
//!   chunk carries its source (`ref:Git tab > ...`,
//!   `docs/guides/profiles.md#...`).
//! - **[`HelpIndex`]:** BM25 in memory over the chunk text (backticked
//!   keys kept whole as tokens), one vector per chunk from the shared
//!   embedder, a weighted fusion of the two lists, the best chunks
//!   packed whole up to `[router.local] chat_budget_tokens` (chars / 3.5).
//!   Nothing over the relevance floor (a plain "write tests for this")
//!   means no excerpt at all.
//! - **[`HelpSlot`]** (one per server, in `Services`) builds the index on
//!   the first retrieved turn - never at start - on the turn's worker;
//!   the vectors come from the KV blob `chat/help_vectors` (keyed
//!   `<corpus sha256>:<embedder model id>`) or are embedded on a
//!   `kludge-help-index` thread, and a turn arriving meanwhile is
//!   lexical only (its label says so).
//! - **The fixed system prompt** a retrieved agent gets
//!   ([`compact_system_prompt`]): [`LOCAL_HELP_PROMPT`], the tabs with a
//!   line each and the global keys - the same text every turn, so the
//!   model's prefix reuse reads it once.
//! - **Other tools' docs** (`[[chat.help_docs]]`,
//!   docs/plans/help-other-tools.md): each tool's markdown files, read from
//!   disk by [`DocsReader`] inside `HelpSlot::index` (a turn's worker,
//!   never the chat lock), re-read only when a file's (size, mtime)
//!   changed; chunked as the guides are but headed `<tool> > <title> >
//!   ...` and sourced `<tool>:<path>#<heading>`, after kludge's corpus.
//!   [`compact_system_prompt_for`] names the tools; with none configured
//!   every text here is 6.3's, byte for byte.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use kludge_storage::KvStore;
use kludge_tab_api::Attachment;
use sha2::{Digest, Sha256};

/// The shipped key reference (every tab of the default build):
/// `docs/guides/keys.md`, generated from the code's key tables.
pub(crate) const HELP_REFERENCE: &str = include_str!("../../../docs/guides/keys.md");

/// The user guides, by repo path.
pub(crate) const GUIDES: &[(&str, &str)] = &[
    (
        "docs/guides/agents.md",
        include_str!("../../../docs/guides/agents.md"),
    ),
    (
        "docs/guides/chat.md",
        include_str!("../../../docs/guides/chat.md"),
    ),
    (
        "docs/guides/cloud.md",
        include_str!("../../../docs/guides/cloud.md"),
    ),
    (
        "docs/guides/coder.md",
        include_str!("../../../docs/guides/coder.md"),
    ),
    (
        "docs/guides/config.md",
        include_str!("../../../docs/guides/config.md"),
    ),
    (
        "docs/guides/db.md",
        include_str!("../../../docs/guides/db.md"),
    ),
    (
        "docs/guides/editor.md",
        include_str!("../../../docs/guides/editor.md"),
    ),
    (
        "docs/guides/files.md",
        include_str!("../../../docs/guides/files.md"),
    ),
    (
        "docs/guides/git.md",
        include_str!("../../../docs/guides/git.md"),
    ),
    (
        "docs/guides/help.md",
        include_str!("../../../docs/guides/help.md"),
    ),
    (
        "docs/guides/http.md",
        include_str!("../../../docs/guides/http.md"),
    ),
    (
        "docs/guides/indexing.md",
        include_str!("../../../docs/guides/indexing.md"),
    ),
    (
        "docs/guides/local-model.md",
        include_str!("../../../docs/guides/local-model.md"),
    ),
    (
        "docs/guides/notes.md",
        include_str!("../../../docs/guides/notes.md"),
    ),
    (
        "docs/guides/profiles.md",
        include_str!("../../../docs/guides/profiles.md"),
    ),
    (
        "docs/guides/rules.md",
        include_str!("../../../docs/guides/rules.md"),
    ),
    (
        "docs/guides/search.md",
        include_str!("../../../docs/guides/search.md"),
    ),
    (
        "docs/guides/settings.md",
        include_str!("../../../docs/guides/settings.md"),
    ),
    (
        "docs/guides/terminal.md",
        include_str!("../../../docs/guides/terminal.md"),
    ),
];

/// Bump when the chunking changes: the corpus hash (and so the cached
/// vectors' key) moves with it.
const CORPUS_VERSION: &str = "help-corpus-2";

/// The question index (docs/plans/help-accuracy.md, design 3): user-style
/// questions per corpus section, `{"source", "q": [...]}` a line, attached
/// to the section as extra retrieval text (never packed).
pub(crate) const HELP_QUERIES: &str = include_str!("../../../docs/slm/help-queries.jsonl");

/// The guide and not-in-kludge training items (`slm dataset --set chat`);
/// their sourced questions join the question index too.
pub(crate) const TRAIN_GUIDES: &str = include_str!("../../../docs/slm/chat-train-guides.jsonl");

// The tunables below were chosen with `kludge slm recall` on the dev set
// (docs/plans/help-accuracy.md, design 4), for nomic-embed-text and the
// bundled BGE-small alike: the most answers whose keys all reach the
// model (`keys`, 86-87% of dev) with the section found for 89-90% of dev
// (`recall`). The recall-best setting (50 words, one part a section)
// finds 2-3 points more sections but brings 9-10 points fewer answers'
// keys: one small part of the right section often lacks them.

/// Most bindings in one key-table chunk (6.3: 25).
pub(crate) const MAX_BINDINGS: usize = 6;
/// About how many words a guide chunk holds before it is split (6.3:
/// 180).
pub(crate) const CHUNK_WORDS: usize = 80;

/// The KV table holding the corpus vectors.
pub(crate) const VECTORS_TABLE: &str = "chat/help_vectors";

/// How deep each ranked list goes into the fusion.
const FUSE_DEPTH: usize = 40;
/// The vector side's weight in the fusion (`1 - VEC_WEIGHT` is the
/// lexical side's): key questions name keys and words the reference
/// uses, so BM25 leads and the vectors lift the paraphrases it misses.
const VEC_WEIGHT: f32 = 0.3;
/// The most chunks one turn's excerpts may hold (6.3: 8).
const MAX_EXCERPTS: usize = 12;
/// The most parts of one section in one turn's excerpts: its two best,
/// so the budget holds more sections (6.3: no limit).
const MAX_PER_SECTION: usize = 2;
/// A question of the index goes to every part of its section.
const QUESTIONS_ALL_PARTS: bool = true;
/// The questions' lexical score's weight (the text's is 1): a quarter, so
/// they lift a section the text alone misses without outvoting a text
/// that matches (dev: 0.25 best of 0.15-1 on both embedders' keys).
const QUESTION_WEIGHT: f32 = 0.25;
/// How far a packed part grows into its section's neighbours: off. On dev
/// it traded found sections for answers' keys about one for one, so it
/// stays a tunable for `slm recall --section-tokens`.
const SECTION_TOKENS: usize = 0;

/// The retrieval's tunables in one place, so `slm recall` can sweep them
/// (`--vec-weight`, `--chunk-words`, ...); the defaults are what the chat
/// runs.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RetrievalParams {
    /// The vector side's weight in the fusion.
    pub vec_weight: f32,
    /// About how many words a guide chunk holds.
    pub chunk_words: usize,
    /// Most bindings in one key-table chunk.
    pub max_bindings: usize,
    /// The most chunks one turn's excerpts may hold.
    pub max_excerpts: usize,
    /// The most parts of one section in a turn's excerpts (small chunks
    /// would otherwise fill the budget with one long section).
    pub max_per_section: usize,
    /// A packed part brings its section's neighbouring parts (nearest
    /// first) up to this many estimated tokens for the section: small
    /// chunks to find a section, more of it to answer from (0: none).
    pub section_tokens: usize,
    /// Attach `help-queries.jsonl`'s questions.
    pub queries: bool,
    /// Attach `chat-train-guides.jsonl`'s sourced questions (`slm recall`
    /// measures dev without them: those are dev's own questions).
    pub guide_questions: bool,
    /// A question goes to every part of its section (its own text then
    /// picks the part), not only the part sharing most of its words.
    pub questions_all_parts: bool,
    /// The questions' BM25 score's weight against the text's.
    pub question_weight: f32,
    /// A relevance floor: the best lexical hit's share of what the query
    /// could score at most, under which no excerpt goes. 0 (the chat's):
    /// none - a turn is skipped only by [`Ranked::skip`]'s rule. 6.3 ran
    /// 0.3, which judged "go to definition" generic; `slm recall --floor
    /// 0.3` measures it.
    pub floor: f32,
}

impl Default for RetrievalParams {
    fn default() -> Self {
        Self {
            vec_weight: VEC_WEIGHT,
            chunk_words: CHUNK_WORDS,
            max_bindings: MAX_BINDINGS,
            max_excerpts: MAX_EXCERPTS,
            max_per_section: MAX_PER_SECTION,
            section_tokens: SECTION_TOKENS,
            queries: true,
            guide_questions: true,
            questions_all_parts: QUESTIONS_ALL_PARTS,
            question_weight: QUESTION_WEIGHT,
            floor: 0.0,
        }
    }
}

/// What a retrieved agent is told, first in its fixed system prompt.
pub(crate) const LOCAL_HELP_PROMPT: &str = "You are the help assistant inside kludge, a terminal \
workbench: one program with a tab per tool and this chat pane at the bottom. You answer questions \
about using kludge - its keys, commands and settings - and write small unit tests for a function \
the user sends.

How to answer:
- Use only the keys below and the excerpts in the user's message (each headed `--- <section> \
(<source>) ---`). They are the current truth: never invent a key, command, flag or setting.
- Write keys exactly as given, in backticks (`<leader> p`, `zM`). `<leader>` is Space unless the \
user changed it.
- Be short: the key or command first, then a sentence or two. Name the source when it helps \
(\"see docs/guides/profiles.md\").
- When the excerpts and the keys below do not cover the question, say so and point to `?` (the \
searchable key help) or the guides. When kludge has no such feature, say so and name the nearest \
thing it does have.
- Unit tests: test exactly the function given - pytest for Python, jest for JavaScript, \
`#[test]` functions for Rust - as one fenced code block, with no explanation unless asked.";

/// One line per tab for the fixed prompt: `[ui] tabs` name, title,
/// letter, what it is.
pub(crate) const TAB_LINES: &[(&str, &str, char, &str)] = &[
    (
        "editor",
        "Editor",
        'e',
        "vim-modal text editor: buffers, splits, folding, LSP, the debugger (F5)",
    ),
    (
        "git",
        "Git",
        'g',
        "lazygit-style status / branches / log / stashes / PRs, the review view, commits with a drafted message",
    ),
    (
        "http",
        "HTTP",
        'h',
        "Bruno-style HTTP client: collections, environments, auth, scripts, history, the runner",
    ),
    (
        "cloud",
        "Cloud",
        'c',
        "Valkey / S3 / DynamoDB / Vault / Lambda browser over the active profile's credentials",
    ),
    (
        "notes",
        "Notes",
        'n',
        "markdown notes with links, backlinks and search; its second view (2) is the DB browser",
    ),
    (
        "settings",
        "Settings",
        's',
        "the config documents as a property grid or raw TOML, their history, the profiles",
    ),
    (
        "files",
        "Files",
        'f',
        "yazi-style three-pane file explorer: preview, marks, bulk file operations",
    ),
];

/// The fixed system prompt of a `retrieved` agent: [`LOCAL_HELP_PROMPT`],
/// this build's tabs with a line each, and the global keys. The same text
/// on every turn (prefix reuse depends on it).
pub(crate) fn compact_system_prompt() -> String {
    static TEXT: OnceLock<String> = OnceLock::new();
    TEXT.get_or_init(|| {
        let mut s = String::from(LOCAL_HELP_PROMPT);
        s.push_str("\n\nTabs (bring one forward with `<leader> <leader>` then its letter):\n");
        for (key, title, letter, what) in TAB_LINES {
            if crate::app::tab_in_build(key) {
                s.push_str(&format!("- {title} ({letter}): {what}\n"));
            }
        }
        s.push_str("\nGlobal keys (every tab):\n");
        for sec in reference_sections(HELP_REFERENCE) {
            if sec.top == GLOBAL_TOP && sec.title == "Global" {
                for l in &sec.lines {
                    s.push_str(l);
                    s.push('\n');
                }
            }
        }
        s.trim_end().to_string()
    })
    .clone()
}

/// [`compact_system_prompt`] for a config with `[[chat.help_docs]]`: after
/// [`LOCAL_HELP_PROMPT`]'s first paragraph, a paragraph naming the tools.
/// No tools: exactly [`compact_system_prompt`] (6.3's text, which the
/// local model was trained on). The same text for one list, every turn.
pub(crate) fn compact_system_prompt_for(docs: &[kludge_config::HelpDocs]) -> String {
    if docs.is_empty() {
        return compact_system_prompt();
    }
    type Key = Vec<(String, String)>;
    static CACHE: OnceLock<Mutex<HashMap<Key, String>>> = OnceLock::new();
    let key: Key = docs
        .iter()
        .map(|d| (d.name.clone(), d.about.trim().to_string()))
        .collect();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = cache.get(&key) {
        return s.clone();
    }
    let tools: Vec<String> = key
        .iter()
        .map(|(name, about)| {
            if about.is_empty() {
                name.clone()
            } else {
                format!("{name} ({about})")
            }
        })
        .collect();
    let para = format!(
        "You also answer questions about these tools, from the excerpts only: {}. When a question \
names one of them, never answer with kludge's keys.",
        tools.join("; ")
    );
    let base = compact_system_prompt();
    let s = match base.split_once("\n\n") {
        Some((first, rest)) => format!("{first}\n\n{para}\n\n{rest}"),
        None => format!("{base}\n\n{para}"),
    };
    cache.insert(key, s.clone());
    s
}

/// The reference's global-keys part, as chunk headings name it.
pub(crate) const GLOBAL_TOP: &str = "Global keys";

/// One `### section` of the key reference.
#[derive(Clone, Debug)]
pub(crate) struct RefSection {
    /// `Git tab` / `Global keys`.
    pub top: String,
    pub title: String,
    /// The binding lines (`- \`key\` - description`).
    pub lines: Vec<String>,
}

/// The `### sections` of a reference (or of one tab's live help, whose
/// text has no `##` line: `top` is then empty).
pub(crate) fn reference_sections(text: &str) -> Vec<RefSection> {
    let mut out: Vec<RefSection> = Vec::new();
    let mut top = String::new();
    for line in text.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            top = ref_top(h);
            continue;
        }
        if let Some(h) = line.strip_prefix("### ") {
            out.push(RefSection {
                top: top.clone(),
                title: h.trim().to_string(),
                lines: Vec::new(),
            });
            continue;
        }
        if line.starts_with("- ")
            && let Some(sec) = out.last_mut()
        {
            sec.lines.push(line.to_string());
        }
    }
    out.retain(|s| s.top != "Tabs");
    out
}

/// A reference `##` heading as chunk headings and sources name it:
/// keys.md's `Global` -> `Global keys`, a tab's title (`Git`) -> `Git
/// tab`; an older reference's `Git tab (#2)` -> `Git tab`.
fn ref_top(h: &str) -> String {
    let h = strip_tab_number(h);
    if h == "Global" {
        GLOBAL_TOP.to_string()
    } else if tab_key_of_title(h).is_some() {
        format!("{h} tab")
    } else {
        h.to_string()
    }
}

/// `Git tab (#2)` -> `Git tab`.
fn strip_tab_number(h: &str) -> &str {
    let h = h.trim();
    match h.rfind(" (#") {
        Some(i) if h.ends_with(')') => &h[..i],
        _ => h,
    }
}

/// A binding line's key and description: `- \`zM\` - Fold all`.
pub(crate) fn binding(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix("- `")?;
    let i = rest.find("` - ")?;
    Some((&rest[..i], rest[i + 4..].trim()))
}

/// The `[ui] tabs` key of a reference tab title.
pub(crate) fn tab_key_of_title(title: &str) -> Option<&'static str> {
    Some(match title {
        "Editor" => "editor",
        "Git" => "git",
        "HTTP" => "http",
        "Cloud" => "cloud",
        "Notes" => "notes",
        "Settings" => "settings",
        "Explorer" | "Files" => "files",
        _ => return None,
    })
}

/// Titles naming the tabs this build lacks (`HTTP tab`, ...), for the
/// guide headings that are about one.
pub(crate) fn tabs_not_in_build(in_build: &dyn Fn(&str) -> bool) -> Vec<&'static str> {
    let mut out = Vec::new();
    for (key, title, _, _) in TAB_LINES {
        if !in_build(key) {
            out.push(*title);
        }
    }
    if !in_build("db") {
        out.push("DB");
    }
    out
}

/// Whether guide `path` belongs to a tab this build has (or to none).
pub(crate) fn guide_in_build(path: &str, in_build: &dyn Fn(&str) -> bool) -> bool {
    match path {
        "docs/guides/http.md" => in_build("http"),
        "docs/guides/cloud.md" => in_build("cloud"),
        "docs/guides/notes.md" => in_build("notes"),
        "docs/guides/settings.md" => in_build("settings"),
        "docs/guides/db.md" => in_build("db"),
        _ => true,
    }
}

/// One retrievable piece of the corpus.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Chunk {
    /// `Git tab > Git tab - Preview pane` / `Profiles > The env part`.
    pub heading: String,
    /// `ref:Git tab > Git tab - Preview pane` /
    /// `docs/guides/profiles.md#The env part`.
    pub source: String,
    /// For a guide chunk, the guide's path.
    pub guide: Option<&'static str>,
    /// The heading path (a guide's title first; a reference chunk's
    /// `[top, section]`).
    pub path: Vec<String>,
    /// Which part of its section (0-based) and of how many.
    pub part: usize,
    pub parts: usize,
    pub text: String,
    /// Already in the fixed system prompt: retrieved, never packed.
    pub in_system: bool,
    /// For a `[[chat.help_docs]]` tool's chunk: the tool's name and the
    /// file's path under the tool's docs root (`docs/USER_GUIDE.md`).
    pub tool: Option<(String, String)>,
    /// Users' questions this chunk answers (the question index): retrieval
    /// text, never packed.
    pub questions: Vec<String>,
}

impl Chunk {
    /// The source as an excerpt header names it: `ref`, the guide path,
    /// or `<tool>: <path>`.
    fn short_source(&self) -> String {
        match (&self.tool, self.guide) {
            (Some((name, rel)), _) => format!("{name}: {rel}"),
            (None, Some(g)) => g.to_string(),
            (None, None) => "ref".to_string(),
        }
    }

    /// A tool chunk's source file as a set names it: `<tool>:<path>`.
    fn tool_file(&self) -> Option<String> {
        self.tool.as_ref().map(|(n, r)| format!("{n}:{r}"))
    }

    /// The chunk as a retrieved turn packs it: `--- heading (source) ---`
    /// then its text.
    pub(crate) fn excerpt(&self) -> String {
        format!(
            "--- {} ({}) ---\n{}\n",
            self.heading,
            self.short_source(),
            self.text.trim_end()
        )
    }

    /// What the embedder reads: the heading, then the text.
    fn indexed_text(&self) -> String {
        format!("{}\n{}", self.heading, self.text)
    }

    /// What BM25 reads: the heading twice (a section's title says what it
    /// is about better than any one of its lines), then the text.
    fn lexical_text(&self) -> String {
        format!("{h}\n{h}\n{}", self.text, h = self.heading)
    }

    /// The questions it answers, as the second BM25 field reads them (its
    /// own documents: a short part sharing its section's questions does
    /// not outscore the part that holds the answer).
    fn question_text(&self) -> String {
        self.questions.join("\n")
    }
}

/// The corpus this build answers from: the shipped reference (tabs not in
/// this build dropped; a tab in `live` - title -> its `### sections` text,
/// `Services::tab_help` - replaced by its live sections), then the guides.
pub(crate) fn corpus_chunks(live: &HashMap<String, String>) -> Vec<Chunk> {
    corpus_chunks_in(live, &this_build)
}

/// The shipped corpus this build answers from (no live tab help),
/// chunked by `params` - what `slm recall` measures.
pub(crate) fn shipped_chunks(params: &RetrievalParams) -> Vec<Chunk> {
    corpus_chunks_with(&HashMap::new(), &this_build, params)
}

/// What this build has: a `[ui] tabs` key, or `db` (the Notes tab's DB
/// view).
pub(crate) fn this_build(key: &str) -> bool {
    match key {
        "db" => cfg!(feature = "tab-db"),
        k => crate::app::tab_in_build(k),
    }
}

/// [`corpus_chunks`] for a build that has the tabs `in_build` says (tests
/// ask for the slim build's from the default one).
pub(crate) fn corpus_chunks_in(
    live: &HashMap<String, String>,
    in_build: &dyn Fn(&str) -> bool,
) -> Vec<Chunk> {
    corpus_chunks_with(live, in_build, &RetrievalParams::default())
}

/// [`corpus_chunks_in`] chunked by `params` (`slm recall`'s sweep).
pub(crate) fn corpus_chunks_with(
    live: &HashMap<String, String>,
    in_build: &dyn Fn(&str) -> bool,
    params: &RetrievalParams,
) -> Vec<Chunk> {
    let mut out = Vec::new();
    let mut done_live: Vec<String> = Vec::new();
    let sections = reference_sections(HELP_REFERENCE);
    let mut i = 0;
    while i < sections.len() {
        let top = sections[i].top.clone();
        let mut j = i;
        while j < sections.len() && sections[j].top == top {
            j += 1;
        }
        let title = top.strip_suffix(" tab").unwrap_or(&top);
        let in_build = tab_key_of_title(title).is_none_or(in_build);
        if in_build {
            match live.get(title) {
                Some(text) => {
                    let mut secs = reference_sections(text);
                    for s in &mut secs {
                        s.top = top.clone();
                    }
                    ref_chunks(&secs, params.max_bindings, &mut out);
                    done_live.push(title.to_string());
                }
                None => ref_chunks(&sections[i..j], params.max_bindings, &mut out),
            }
        }
        i = j;
    }
    // A live tab the shipped reference doesn't have (a newer tab than the
    // file): its sections too.
    let mut extra: Vec<(&String, &String)> = live
        .iter()
        .filter(|(t, _)| !done_live.contains(t))
        .filter(|(t, _)| tab_key_of_title(t).is_none_or(in_build))
        .collect();
    extra.sort();
    for (title, text) in extra {
        let mut secs = reference_sections(text);
        for s in &mut secs {
            s.top = format!("{title} tab");
        }
        ref_chunks(&secs, params.max_bindings, &mut out);
    }
    let missing = tabs_not_in_build(in_build);
    for (path, text) in GUIDES {
        if guide_in_build(path, in_build) {
            guide_chunks(path, text, &missing, params.chunk_words, &mut out);
        }
    }
    attach_questions(&mut out, params);
    out
}

/// Every (source, question) of the question index's files: each line of
/// `help-queries.jsonl` (`{"source", "q": [...]}`), and the train guides'
/// sourced `guide` lines. A line that does not parse is skipped here
/// (`sets::parse_queries` refuses it in the tests).
pub(crate) fn question_lines(queries: bool, guides: bool) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let lines = |t: &'static str| {
        t.lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
    };
    if queries {
        for v in lines(HELP_QUERIES) {
            let Some(src) = v.get("source").and_then(|s| s.as_str()) else {
                continue;
            };
            for q in v.get("q").and_then(|q| q.as_array()).into_iter().flatten() {
                if let Some(q) = q.as_str().filter(|q| !q.trim().is_empty()) {
                    out.push((src.to_string(), q.to_string()));
                }
            }
        }
    }
    if guides {
        for v in lines(TRAIN_GUIDES) {
            let kind = v.get("kind").and_then(|k| k.as_str());
            let src = v.get("source").and_then(|s| s.as_str());
            let q = v.get("q").and_then(|q| q.as_str());
            if let (Some("guide"), Some(src), Some(q)) = (kind, src, q) {
                out.push((src.to_string(), q.to_string()));
            }
        }
    }
    out
}

/// Attach the question index to `chunks`: each question to every part
/// of its section (`questions_all_parts`), or to the part that shares
/// most of its words (the first on a tie); a source this build lacks (a
/// tab not built in) is skipped.
fn attach_questions(chunks: &mut [Chunk], params: &RetrievalParams) {
    for (src, q) in question_lines(params.queries, params.guide_questions) {
        let Ok(parts) = resolve_source(chunks, &src) else {
            continue;
        };
        if params.questions_all_parts {
            for i in parts {
                if !chunks[i].questions.contains(&q) {
                    chunks[i].questions.push(q.clone());
                }
            }
            continue;
        }
        let best = if parts.len() == 1 {
            parts[0]
        } else {
            let words: std::collections::HashSet<String> = tokens(&q).into_iter().collect();
            let mut best = (parts[0], 0usize);
            for &i in &parts {
                let shared: std::collections::HashSet<String> = tokens(&chunks[i].text)
                    .into_iter()
                    .filter(|t| words.contains(t))
                    .collect();
                if shared.len() > best.1 {
                    best = (i, shared.len());
                }
            }
            best.0
        };
        if !chunks[best].questions.contains(&q) {
            chunks[best].questions.push(q);
        }
    }
}

fn ref_chunks(sections: &[RefSection], max_bindings: usize, out: &mut Vec<Chunk>) {
    for s in sections {
        if s.lines.is_empty() {
            continue;
        }
        let heading = format!("{} > {}", s.top, s.title);
        let parts: Vec<&[String]> = s.lines.chunks(max_bindings.max(1)).collect();
        let n = parts.len();
        for (k, lines) in parts.into_iter().enumerate() {
            out.push(Chunk {
                heading: heading.clone(),
                source: format!("ref:{heading}"),
                guide: None,
                path: vec![s.top.clone(), s.title.clone()],
                part: k,
                parts: n,
                text: lines.join("\n"),
                in_system: s.top == GLOBAL_TOP && s.title == "Global",
                tool: None,
                questions: Vec::new(),
            });
        }
    }
}

/// A markdown heading line outside a fence: its level and text.
fn heading_of(line: &str) -> Option<(usize, &str)> {
    let level = line.bytes().take_while(|&b| b == b'#').count();
    if level == 0 || level > 6 {
        return None;
    }
    let rest = line[level..].strip_prefix(' ')?;
    Some((level, rest.trim()))
}

/// A markdown file's `#` title (empty when it has none) and its sections
/// as (heading path, body lines), fences respected.
pub(crate) type Sections<'a> = (String, Vec<(Vec<String>, Vec<&'a str>)>);

pub(crate) fn markdown_sections(text: &str) -> Sections<'_> {
    let mut sections: Vec<(Vec<String>, Vec<&str>)> = Vec::new();
    let mut stack: Vec<(usize, String)> = Vec::new();
    let mut body: Vec<&str> = Vec::new();
    let mut fence: Option<&str> = None;
    let mut title = String::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        if let Some(f) = fence {
            if trimmed.starts_with(f) {
                fence = None;
            }
            body.push(line);
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fence = Some(if trimmed.starts_with("```") {
                "```"
            } else {
                "~~~"
            });
            body.push(line);
            continue;
        }
        if let Some((level, h)) = heading_of(line) {
            let hp: Vec<String> = stack.iter().map(|(_, t)| t.clone()).collect();
            sections.push((hp, std::mem::take(&mut body)));
            while stack.last().is_some_and(|(l, _)| *l >= level) {
                stack.pop();
            }
            if level == 1 && title.is_empty() {
                title = h.to_string();
            }
            stack.push((level, h.to_string()));
            continue;
        }
        body.push(line);
    }
    let hp: Vec<String> = stack.iter().map(|(_, t)| t.clone()).collect();
    sections.push((hp, body));
    (title, sections)
}

/// Whether a guide heading path is about a tab (or view) this build
/// lacks: `missing` from [`tabs_not_in_build`].
pub(crate) fn names_missing_tab(hpath: &[String], missing: &[&str]) -> bool {
    hpath.iter().any(|h| {
        missing.iter().any(|t| {
            let low = h.to_ascii_lowercase();
            let t = t.to_ascii_lowercase();
            low.contains(&format!("{t} tab")) || low.contains(&format!("{t} view"))
        })
    })
}

fn guide_chunks(
    path: &'static str,
    text: &str,
    missing: &[&str],
    chunk_words: usize,
    out: &mut Vec<Chunk>,
) {
    let (mut title, sections) = markdown_sections(text);
    if title.is_empty() {
        // No `# title`: the file's name.
        let name = path.rsplit('/').next().unwrap_or(path);
        title = name.strip_suffix(".md").unwrap_or(name).to_string();
    }
    for (mut hpath, lines) in sections {
        if lines.iter().all(|l| l.trim().is_empty()) {
            continue;
        }
        if hpath.is_empty() {
            hpath.push(title.clone());
        }
        if names_missing_tab(&hpath, missing) {
            continue;
        }
        let heading = hpath.join(" > ");
        let last = hpath.last().cloned().unwrap_or_default();
        let parts = split_words(&lines, chunk_words);
        let n = parts.len();
        for (k, text) in parts.into_iter().enumerate() {
            out.push(Chunk {
                heading: heading.clone(),
                source: format!("{path}#{last}"),
                guide: Some(path),
                path: hpath.clone(),
                part: k,
                parts: n,
                text,
                in_system: false,
                tool: None,
                questions: Vec::new(),
            });
        }
    }
}

/// One `[[chat.help_docs]]` file's chunks, as a guide's (headings, fences
/// respected, about [`CHUNK_WORDS`] a chunk) but headed `<tool> > <doc
/// title> > <heading path>` and sourced `<tool>:<rel>#<heading>`: the
/// tool's name in every heading is what tells its panes from kludge's.
pub(crate) fn tool_doc_chunks(tool: &str, rel: &str, text: &str, out: &mut Vec<Chunk>) {
    let (mut title, sections) = markdown_sections(text);
    if title.is_empty() {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        title = name
            .strip_suffix(".md")
            .or_else(|| name.strip_suffix(".MD"))
            .unwrap_or(name)
            .to_string();
    }
    for (mut hpath, lines) in sections {
        if lines.iter().all(|l| l.trim().is_empty()) {
            continue;
        }
        if hpath.first() != Some(&title) {
            hpath.insert(0, title.clone());
        }
        let heading = format!("{tool} > {}", hpath.join(" > "));
        let last = hpath.last().cloned().unwrap_or_default();
        let parts = split_words(&lines, CHUNK_WORDS);
        let n = parts.len();
        for (k, text) in parts.into_iter().enumerate() {
            out.push(Chunk {
                heading: heading.clone(),
                source: format!("{tool}:{rel}#{last}"),
                guide: None,
                path: hpath.clone(),
                part: k,
                parts: n,
                text,
                in_system: false,
                tool: Some((tool.to_string(), rel.to_string())),
                questions: Vec::new(),
            });
        }
    }
}

/// Every tool's chunks, in config order.
pub(crate) fn tool_chunks(tools: &[ToolText]) -> Vec<Chunk> {
    let mut out = Vec::new();
    for t in tools {
        for (rel, text) in &t.files {
            tool_doc_chunks(&t.name, rel, text, &mut out);
        }
    }
    out
}

// ------------------------------------------------- the tools' doc files

/// A file over this is skipped (counted).
pub(crate) const MAX_DOC_BYTES: u64 = 256 * 1024;
/// A tool's text stops here: the file that would pass it, and every one
/// after, is skipped (counted).
pub(crate) const MAX_TOOL_BYTES: u64 = 1024 * 1024;

/// One tool's docs as read: `(path under the tool's docs root, text)`.
#[derive(Clone, Debug)]
pub(crate) struct ToolText {
    pub name: String,
    pub files: Vec<(String, Arc<str>)>,
}

/// What one read found for a tool: files taken, and the ones left out by
/// reason.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ToolCount {
    pub name: String,
    pub files: usize,
    pub missing: usize,
    pub unreadable: usize,
    pub oversized: usize,
    pub capped: usize,
}

impl ToolCount {
    /// `plyterm 4 files` / `ermine 3 files (1 missing, 1 over 256 KB)`.
    fn describe(&self) -> String {
        let mut s = format!(
            "{} {} file{}",
            self.name,
            self.files,
            if self.files == 1 { "" } else { "s" }
        );
        let mut why = Vec::new();
        if self.missing > 0 {
            why.push(format!("{} missing", self.missing));
        }
        if self.unreadable > 0 {
            why.push(format!("{} unreadable", self.unreadable));
        }
        if self.oversized > 0 {
            why.push(format!(
                "{} over {} KB",
                self.oversized,
                MAX_DOC_BYTES / 1024
            ));
        }
        if self.capped > 0 {
            why.push(format!(
                "{} past the {} MB cap",
                self.capped,
                MAX_TOOL_BYTES / (1024 * 1024)
            ));
        }
        if !why.is_empty() {
            s.push_str(&format!(" ({})", why.join(", ")));
        }
        s
    }
}

/// `kludge server status`'s line for one read's counts.
pub(crate) fn docs_status_line(counts: &[ToolCount]) -> String {
    let tools: Vec<String> = counts.iter().map(ToolCount::describe).collect();
    format!("help docs: {}", tools.join(", "))
}

/// A file's stat signature: a change in either means a re-read.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Sig {
    size: u64,
    mtime: Option<std::time::SystemTime>,
}

/// One read of every tool's docs.
pub(crate) struct DocsRead {
    pub tools: Vec<ToolText>,
    pub counts: Vec<ToolCount>,
    /// Changes with any file's signature, the file list or the tools.
    pub key: String,
    /// Files actually read this time (an unchanged one is not).
    pub fresh: u32,
    /// New or changed problems, one line each, for the server log.
    pub problems: Vec<String>,
}

/// Reads the tools' doc files, re-reading only a file whose (size,
/// mtime) changed since the last read; a file no longer listed is
/// dropped from the cache. Blocking file I/O: a worker's, never the chat
/// lock's.
#[derive(Default)]
pub(crate) struct DocsReader {
    files: HashMap<std::path::PathBuf, (Sig, Arc<str>)>,
    problems: HashMap<std::path::PathBuf, String>,
}

/// Whether a directory entry named `name` is one of the docs taken.
fn doc_file_taken(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    !name.starts_with('.')
        && low.ends_with(".md")
        && !low.starts_with("changelog")
        && name != "CLAUDE.md"
}

/// The deepest directory holding every one of `dirs`.
fn common_root(dirs: &[std::path::PathBuf]) -> std::path::PathBuf {
    let Some(first) = dirs.first() else {
        return std::path::PathBuf::from("/");
    };
    let mut root = first.clone();
    for d in &dirs[1..] {
        while !d.starts_with(&root) {
            if !root.pop() {
                return std::path::PathBuf::from("/");
            }
        }
    }
    root
}

impl DocsReader {
    /// Read every tool of `docs` (see the type's docs).
    pub(crate) fn read(&mut self, docs: &[kludge_config::HelpDocs]) -> DocsRead {
        use std::path::PathBuf;
        let mut out = DocsRead {
            tools: Vec::new(),
            counts: Vec::new(),
            key: String::new(),
            fresh: 0,
            problems: Vec::new(),
        };
        let mut seen: HashMap<PathBuf, (Sig, Arc<str>)> = HashMap::new();
        let mut problems: HashMap<PathBuf, String> = HashMap::new();
        let mut key = Sha256::new();
        for d in docs {
            key.update(d.name.as_bytes());
            key.update([0]);
            let mut count = ToolCount {
                name: d.name.clone(),
                ..Default::default()
            };
            let mut text = ToolText {
                name: d.name.clone(),
                files: Vec::new(),
            };
            // The docs root (what a chunk's path is relative to) comes from
            // the entries as written, not from what is on disk, so a file
            // going missing does not move every other file's source.
            let entries = d.resolved_docs();
            let roots: Vec<PathBuf> = entries
                .iter()
                .map(|p| {
                    let is_md = p.extension().is_some_and(|x| x.eq_ignore_ascii_case("md"));
                    match p.parent() {
                        Some(parent) if is_md => parent.to_path_buf(),
                        _ => p.clone(),
                    }
                })
                .collect();
            let mut files: Vec<PathBuf> = Vec::new();
            for p in entries {
                match std::fs::metadata(&p) {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        count.missing += 1;
                        problems.insert(p, "missing".into());
                    }
                    Err(e) => {
                        count.unreadable += 1;
                        problems.insert(p, format!("unreadable: {e}"));
                    }
                    Ok(m) if m.is_dir() => match std::fs::read_dir(&p) {
                        Ok(rd) => {
                            let mut v: Vec<PathBuf> = rd
                                .filter_map(Result::ok)
                                .filter(|e| e.file_type().is_ok_and(|t| !t.is_dir()))
                                .filter(|e| doc_file_taken(&e.file_name().to_string_lossy()))
                                .map(|e| e.path())
                                .collect();
                            v.sort();
                            files.extend(v);
                        }
                        Err(e) => {
                            count.unreadable += 1;
                            problems.insert(p, format!("unreadable: {e}"));
                        }
                    },
                    Ok(_) => files.push(p),
                }
            }
            let mut uniq: Vec<PathBuf> = Vec::new();
            for f in files {
                if !uniq.contains(&f) {
                    uniq.push(f);
                }
            }
            let root = common_root(&roots);
            let mut total: u64 = 0;
            let mut capped = false;
            for f in uniq {
                let meta = match std::fs::metadata(&f) {
                    // A link to a directory in a listed directory.
                    Ok(m) if m.is_dir() => continue,
                    Ok(m) => m,
                    Err(e) => {
                        count.unreadable += 1;
                        problems.insert(f, format!("unreadable: {e}"));
                        continue;
                    }
                };
                let size = meta.len();
                if size > MAX_DOC_BYTES {
                    count.oversized += 1;
                    problems.insert(
                        f,
                        format!("{size} bytes, over {} KB: skipped", MAX_DOC_BYTES / 1024),
                    );
                    continue;
                }
                if capped || total + size > MAX_TOOL_BYTES {
                    capped = true;
                    count.capped += 1;
                    problems.insert(
                        f,
                        format!(
                            "past the tool's {} MB cap: skipped",
                            MAX_TOOL_BYTES / (1024 * 1024)
                        ),
                    );
                    continue;
                }
                let sig = Sig {
                    size,
                    mtime: meta.modified().ok(),
                };
                let body = match self.files.get(&f).filter(|(s, _)| *s == sig) {
                    Some((_, t)) => t.clone(),
                    None => {
                        out.fresh += 1;
                        match std::fs::read(&f).map(String::from_utf8) {
                            Ok(Ok(t)) => Arc::<str>::from(t),
                            Ok(Err(_)) => {
                                count.unreadable += 1;
                                problems.insert(f, "not UTF-8 text".into());
                                continue;
                            }
                            Err(e) => {
                                count.unreadable += 1;
                                problems.insert(f, format!("unreadable: {e}"));
                                continue;
                            }
                        }
                    }
                };
                total += size;
                count.files += 1;
                let rel = f
                    .strip_prefix(&root)
                    .unwrap_or(&f)
                    .to_string_lossy()
                    .replace('\\', "/");
                key.update(rel.as_bytes());
                key.update([0]);
                key.update(size.to_le_bytes());
                if let Some(t) = sig
                    .mtime
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                {
                    key.update(t.as_nanos().to_le_bytes());
                }
                key.update([1]);
                text.files.push((rel, body.clone()));
                seen.insert(f, (sig, body));
            }
            key.update([2]);
            out.tools.push(text);
            out.counts.push(count);
        }
        for (p, why) in &problems {
            if self.problems.get(p) != Some(why) {
                let tool = docs
                    .iter()
                    .find(|d| d.resolved_docs().iter().any(|r| p.starts_with(r) || r == p))
                    .map_or("?", |d| d.name.as_str());
                out.problems
                    .push(format!("help docs: {tool}: {}: {why}", p.display()));
            }
        }
        out.problems.sort();
        self.problems = problems;
        // Disk wins, and a file no longer listed leaves the cache.
        self.files = seen;
        out.key = format!("{:x}", key.finalize());
        out
    }
}

/// `lines` cut into pieces of about `max` words: at blank lines between
/// blocks (a fenced block is one), a block over `max` on its own at its
/// lines.
fn split_words(lines: &[&str], max: usize) -> Vec<String> {
    // Blocks: runs of lines between blank lines, fences kept whole.
    let mut blocks: Vec<Vec<&str>> = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    let mut fence: Option<&str> = None;
    for &l in lines {
        let t = l.trim_start();
        match fence {
            Some(f) => {
                cur.push(l);
                if t.starts_with(f) {
                    fence = None;
                }
                continue;
            }
            None if t.starts_with("```") || t.starts_with("~~~") => {
                fence = Some(if t.starts_with("```") { "```" } else { "~~~" });
                cur.push(l);
                continue;
            }
            None => {}
        }
        if l.trim().is_empty() {
            if !cur.is_empty() {
                blocks.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(l);
        }
    }
    if !cur.is_empty() {
        blocks.push(cur);
    }
    let words = |ls: &[&str]| {
        ls.iter()
            .map(|l| l.split_whitespace().count())
            .sum::<usize>()
    };
    let mut out: Vec<String> = Vec::new();
    let mut acc: Vec<String> = Vec::new();
    let mut acc_words = 0;
    let flush = |acc: &mut Vec<String>, acc_words: &mut usize, out: &mut Vec<String>| {
        if !acc.is_empty() {
            out.push(acc.join("\n\n"));
            acc.clear();
            *acc_words = 0;
        }
    };
    for b in blocks {
        let w = words(&b);
        if w > max {
            flush(&mut acc, &mut acc_words, &mut out);
            // A long block alone: cut at its lines.
            let mut piece: Vec<&str> = Vec::new();
            let mut pw = 0;
            for l in b {
                let lw = l.split_whitespace().count();
                if pw + lw > max && !piece.is_empty() {
                    out.push(piece.join("\n"));
                    piece.clear();
                    pw = 0;
                }
                piece.push(l);
                pw += lw;
            }
            if !piece.is_empty() {
                out.push(piece.join("\n"));
            }
            continue;
        }
        if acc_words + w > max {
            flush(&mut acc, &mut acc_words, &mut out);
        }
        acc.push(b.join("\n"));
        acc_words += w;
    }
    flush(&mut acc, &mut acc_words, &mut out);
    out
}

/// The sha256 of the corpus (with the chunking version): the cached
/// vectors' key.
pub(crate) fn corpus_sha(chunks: &[Chunk]) -> String {
    let mut h = Sha256::new();
    h.update(CORPUS_VERSION.as_bytes());
    for c in chunks {
        h.update(c.source.as_bytes());
        h.update([0]);
        h.update(c.heading.as_bytes());
        h.update([0]);
        h.update(c.text.as_bytes());
        for q in &c.questions {
            h.update([2]);
            h.update(q.as_bytes());
        }
        h.update([1]);
    }
    format!("{:x}", h.finalize())
}

/// The chunks a set source (`docs/guides/x.md#Heading`, `ref:<top> >
/// <section>`) names: every part of that section. `Err` names what did
/// not resolve.
pub(crate) fn resolve_source(chunks: &[Chunk], src: &str) -> Result<Vec<usize>, String> {
    let src = src.trim();
    let hits: Vec<usize> = if let Some(r) = src.strip_prefix("ref:") {
        let r = r.trim();
        chunks
            .iter()
            .enumerate()
            .filter(|(_, c)| c.guide.is_none() && c.heading == r)
            .map(|(i, _)| i)
            .collect()
    } else if let Some((path, h)) = src.split_once('#') {
        let h = h.trim_start_matches('#').trim();
        let path = path.trim();
        chunks
            .iter()
            .enumerate()
            .filter(|(_, c)| c.guide == Some(path) || c.tool_file().as_deref() == Some(path))
            .filter(|(_, c)| c.path.last().is_some_and(|l| l.trim() == h))
            .map(|(i, _)| i)
            .collect()
    } else {
        return Err(format!(
            "`{src}` is neither `docs/guides/<file>.md#<heading>` nor `ref:<tab> tab > <section>`"
        ));
    };
    if hits.is_empty() {
        if let Some(tool) = tool_of_source(src) {
            return Err(format!(
                "`{src}` names no section of the `{tool}` docs [[chat.help_docs]] configures here"
            ));
        }
        return Err(format!(
            "`{src}` names no section of the shipped reference or guides"
        ));
    }
    Ok(hits)
}

/// The tool a `<tool>:<path>#<heading>` source names (`None` for a
/// kludge source: `ref:...`, `docs/guides/...`).
pub(crate) fn tool_of_source(src: &str) -> Option<&str> {
    let (head, _) = src.trim().split_once('#')?;
    let (tool, _) = head.split_once(':')?;
    let ok = !tool.is_empty()
        && tool != "ref"
        && tool
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    ok.then_some(tool)
}

// ---------------------------------------------------------------- BM25

const STOPWORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "by", "can", "do", "does", "for", "from", "how",
    "i", "if", "in", "is", "it", "its", "me", "my", "of", "on", "or", "so", "that", "the", "then",
    "this", "to", "what", "when", "where", "which", "with", "you", "your", "there", "into", "use",
    "using", "get", "way", "want", "should", "will", "would", "could", "has", "have", "was",
    "were", "about", "any", "all", "some",
];

/// A light stem: plural and verb endings, so `hunks` meets `hunk` and
/// `copied` meets `copy`.
pub(crate) fn stem(w: &str) -> String {
    let n = w.len();
    if n > 4 && (w.ends_with("ies") || w.ends_with("ied")) {
        return format!("{}y", &w[..n - 3]);
    }
    if n > 5 && w.ends_with("ing") {
        return w[..n - 3].to_string();
    }
    if n > 4 && w.ends_with("ed") {
        return w[..n - 2].to_string();
    }
    if n > 4
        && ["ches", "shes", "xes", "sses", "zes"]
            .iter()
            .any(|e| w.ends_with(e))
    {
        return w[..n - 2].to_string();
    }
    if n > 3 && w.ends_with('s') && !w.ends_with("ss") && !w.ends_with("us") {
        return w[..n - 1].to_string();
    }
    w.to_string()
}

/// BM25's tokens of `text`: lowercased, stemmed words (stopwords and
/// single characters out), plus each backticked span whole (`` `zM` ``,
/// `` `<leader> f` ``) as its own token.
pub(crate) fn tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(a) = rest.find('`') {
        let after = &rest[a + 1..];
        match after.find('`') {
            Some(b) if b > 0 && b <= 40 => {
                out.push(format!("`{}`", after[..b].trim()));
                rest = &after[b + 1..];
            }
            _ => rest = after,
        }
    }
    for w in text.split(|c: char| !c.is_alphanumeric()) {
        if w.len() < 2 {
            continue;
        }
        let low = w.to_lowercase();
        if STOPWORDS.contains(&low.as_str()) {
            continue;
        }
        out.push(stem(&low));
    }
    out
}

/// Words that say nothing about kludge by themselves: the language of a
/// "write tests for this" or "explain this code" turn (stemmed forms).
const GENERIC: &[&str] = &[
    "write",
    "writ",
    "test",
    "unit",
    "function",
    "code",
    "refactor",
    "explain",
    "fix",
    "bug",
    "method",
    "class",
    "implement",
    "add",
    "make",
    "create",
    "generate",
    "help",
    "please",
    "give",
    "show",
    "tell",
    "need",
    "work",
    "pytest",
    "jest",
    "rust",
    "python",
    "javascript",
    "js",
    "py",
    "typescript",
    "ts",
    "snippet",
    "example",
    "return",
    "value",
    "case",
    "edge",
    "cover",
    "coverage",
    "simple",
    "small",
    "trivial",
    "given",
    "here",
    "below",
    "above",
    "following",
    "doe",
    "mean",
    "wrong",
    "error",
    "fail",
    "pass",
    "check",
    "verify",
    "assert",
    "input",
    "output",
    "result",
    "better",
    "improve",
    "optimize",
    "faster",
    "clean",
    "cleaner",
    "readable",
    "comment",
    "docstring",
    "type",
    "hint",
    "variable",
    "loop",
    "list",
    "string",
    "number",
    "integer",
    "int",
    "array",
    "dict",
    "object",
    "argument",
    "parameter",
    "call",
    "line",
    "file",
    "program",
    "script",
];

/// Whether `query` has a word beyond [`GENERIC`] (and the stopwords), or
/// a backticked span `known` says the corpus has (`` `zM` ``, not a
/// function name).
pub(crate) fn is_about_kludge(query: &str, known: &dyn Fn(&str) -> bool) -> bool {
    // The words outside backticks: inside them is a name (`parse_args`)
    // or a key, and only a key the corpus knows counts.
    let mut plain = String::new();
    for (i, part) in query.split('`').enumerate() {
        if i % 2 == 0 {
            plain.push_str(part);
            plain.push(' ');
        }
    }
    tokens(query).iter().any(|t| t.starts_with('`') && known(t))
        || tokens(&plain)
            .iter()
            .any(|t| !t.starts_with('`') && !GENERIC.contains(&t.as_str()))
}

/// A user's word -> the words kludge's reference uses for it (query
/// expansion, at half weight): "switch profile" should meet "Profile
/// picker", "end a session" meet "Quit".
const SYNONYMS: &[(&str, &[&str])] = &[
    ("switch", &["picker", "set"]),
    ("change", &["set", "edit"]),
    ("end", &["quit", "exit"]),
    ("exit", &["quit"]),
    ("leave", &["quit", "close"]),
    ("copy", &["yank", "clipboard"]),
    ("paste", &["clipboard"]),
    ("collapse", &["fold"]),
    ("expand", &["unfold", "open"]),
    ("delete", &["remove", "drop", "discard"]),
    ("remove", &["delete", "drop"]),
    ("find", &["search", "filter"]),
    ("search", &["find", "filter"]),
    ("rename", &["move"]),
    ("shortcut", &["key", "keymap"]),
    ("hotkey", &["key", "keymap"]),
];

/// The query's terms with their weights: its own tokens at 1, their
/// [`SYNONYMS`] at 0.5 (a term already there keeps its weight).
pub(crate) fn query_terms(query: &str) -> Vec<(String, f32)> {
    let mut out: Vec<(String, f32)> = Vec::new();
    let own = tokens(query);
    for t in &own {
        if !out.iter().any(|(x, _)| x == t) {
            out.push((t.clone(), 1.0));
        }
    }
    for t in &own {
        let Some((_, alts)) = SYNONYMS.iter().find(|(w, _)| stem(w) == *t) else {
            continue;
        };
        for a in *alts {
            let a = stem(a);
            if !out.iter().any(|(x, _)| *x == a) {
                out.push((a, 0.5));
            }
        }
    }
    out
}

/// BM25 over the chunks, in memory.
pub(crate) struct Bm25 {
    /// token -> (chunk, term frequency)
    postings: HashMap<String, Vec<(u32, u32)>>,
    lens: Vec<u32>,
    avg: f32,
    n: usize,
}

const K1: f32 = 1.2;
const B: f32 = 0.75;

impl Bm25 {
    pub(crate) fn new(docs: &[String]) -> Self {
        let mut postings: HashMap<String, Vec<(u32, u32)>> = HashMap::new();
        let mut lens = Vec::with_capacity(docs.len());
        for (i, d) in docs.iter().enumerate() {
            let toks = tokens(d);
            lens.push(toks.len() as u32);
            let mut tf: HashMap<String, u32> = HashMap::new();
            for t in toks {
                *tf.entry(t).or_default() += 1;
            }
            for (t, f) in tf {
                postings.entry(t).or_default().push((i as u32, f));
            }
        }
        let n = docs.len();
        let avg = if n == 0 {
            1.0
        } else {
            (lens.iter().map(|&l| l as f32).sum::<f32>() / n as f32).max(1.0)
        };
        Self {
            postings,
            lens,
            avg,
            n,
        }
    }

    fn idf(&self, df: usize) -> f32 {
        let n = self.n as f32;
        let df = df as f32;
        ((n - df + 0.5) / (df + 0.5) + 1.0).ln()
    }

    /// Every chunk with a score, best first, and the most the query could
    /// score (each of its known terms at its idf x (k1 + 1); a term the
    /// corpus lacks counts at the rarest term's idf).
    pub(crate) fn search(&self, query: &str) -> (Vec<(usize, f32)>, f32) {
        self.search_terms(&query_terms(query))
    }

    /// Whether any document holds `token` (one of [`tokens`]'s).
    pub(crate) fn has_token(&self, token: &str) -> bool {
        self.postings.contains_key(token)
    }

    /// [`Self::search`] over weighted terms (a query's own at 1, its
    /// expansions under 1 - those never count toward the most it could
    /// score).
    pub(crate) fn search_terms(&self, terms: &[(String, f32)]) -> (Vec<(usize, f32)>, f32) {
        let mut scores: HashMap<u32, f32> = HashMap::new();
        let mut best = 0.0;
        let max_idf = self.idf(0);
        for (t, w) in terms.iter().map(|(t, w)| (t, *w)) {
            let own = w >= 1.0;
            let Some(post) = self.postings.get(t) else {
                if own {
                    best += max_idf * (K1 + 1.0);
                }
                continue;
            };
            let idf = self.idf(post.len());
            if own {
                best += idf * (K1 + 1.0);
            }
            for &(d, f) in post {
                let f = f as f32;
                let len = self.lens[d as usize] as f32;
                let s = w * idf * f * (K1 + 1.0) / (f + K1 * (1.0 - B + B * len / self.avg));
                *scores.entry(d).or_default() += s;
            }
        }
        let mut v: Vec<(usize, f32)> = scores.into_iter().map(|(d, s)| (d as usize, s)).collect();
        v.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.0.cmp(&b.0))
        });
        (v, best)
    }
}

// ---------------------------------------------------------- the index

/// The corpus, its BM25 and (once embedded) its vectors.
pub(crate) struct HelpIndex {
    pub chunks: Vec<Chunk>,
    pub sha: String,
    /// The fusion weight, excerpt cap and floor it ranks and packs by.
    pub params: RetrievalParams,
    /// BM25 over each chunk's questions (the question index's lexical
    /// half), added to the text's score.
    qbm25: Bm25,
    /// The chunks' questions, each text once, in [`Self::embed_texts`]
    /// order (after the chunks), with the chunks that hold it.
    questions: Vec<(String, Vec<usize>)>,
    bm25: Bm25,
    vectors: OnceLock<Vec<Vec<f32>>>,
    /// The excerpt attachment's first paragraph: [`EXCERPT_INTRO`], or
    /// [`excerpt_intro`]'s naming the tools.
    intro: String,
}

/// One turn's ranking.
#[derive(Debug, Clone)]
pub(crate) struct Ranked {
    /// Chunk indices, best first (fused when vectors were used).
    pub order: Vec<usize>,
    /// The best lexical hit over what the query could score at most.
    pub relevance: f32,
    /// Vectors took part.
    pub semantic: bool,
    /// No excerpt for this turn: it carries something to work on (a
    /// selection, a file) and its words are all general programming
    /// vocabulary (`GENERIC`: "write unit tests for this"), or it has no
    /// word at all. A turn routed to a help agent is a help question
    /// otherwise, and gets the best hits.
    pub skip: bool,
}

/// What a set wants of the packed excerpts (`slm dataset`): a chunk that
/// must be there (it replaces the lowest hits), or chunks that must not.
#[derive(Debug, Default, Clone)]
pub(crate) struct PackAdjust {
    pub include: Option<usize>,
    pub exclude: Vec<usize>,
}

/// One turn's packed excerpts.
#[derive(Clone)]
pub(crate) struct Packed {
    pub chunks: Vec<usize>,
    pub attachment: Attachment,
    pub tokens: usize,
}

/// The intro of the excerpt attachment.
pub(crate) const EXCERPT_INTRO: &str = "Excerpts from kludge's key reference and user guides, best first. \
Answer from these and the keys in your instructions; say so when they do not cover the question.\n\n";

/// Most sections a sources line names.
pub(crate) const MAX_SOURCES: usize = 3;

/// The transcript line a retrieved help answer ends with: the packed
/// excerpts' sections, best first, each once, at most [`MAX_SOURCES`] -
/// `sources: Git tab > Review view (docs/guides/git.md), Git tab -
/// Preview pane (key reference)`. ASCII only (a heading's other
/// characters as `-`). `None` when nothing was packed.
pub(crate) fn sources_line(chunks: &[Chunk], packed: &[usize]) -> Option<String> {
    let mut seen: Vec<&str> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    for &i in packed {
        let Some(c) = chunks.get(i) else { continue };
        if seen.contains(&c.source.as_str()) {
            continue;
        }
        seen.push(&c.source);
        let name = match (&c.tool, c.guide) {
            (Some(_), _) | (None, Some(_)) => format!("{} ({})", c.heading, c.short_source()),
            (None, None) => {
                // `Git tab > Git tab - Preview pane`: the section's own
                // title says it once.
                let tab = c.path[0].strip_suffix(" tab").unwrap_or(&c.path[0]);
                let title = match c.path.get(1) {
                    Some(t) if t.starts_with(tab) => t.clone(),
                    _ => c.heading.clone(),
                };
                format!("{title} (key reference)")
            }
        };
        names.push(name);
        if names.len() >= MAX_SOURCES {
            break;
        }
    }
    if names.is_empty() {
        return None;
    }
    let line = format!("sources: {}", names.join(", "));
    Some(
        line.chars()
            .map(|ch| {
                if ch.is_ascii() && !ch.is_ascii_control() {
                    ch
                } else {
                    '-'
                }
            })
            .collect(),
    )
}

/// The excerpt intro for a corpus with `tools`' docs in it (none:
/// [`EXCERPT_INTRO`]).
pub(crate) fn excerpt_intro(tools: &[String]) -> String {
    let names = match tools {
        [] => return EXCERPT_INTRO.to_string(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    format!(
        "Excerpts from kludge's key reference and user guides and from the docs of {names}, best \
first. Answer from these and the keys in your instructions; say so when they do not cover the \
question.\n\n"
    )
}

impl HelpIndex {
    /// An index over kludge's chunks alone (tests).
    #[cfg(test)]
    pub(crate) fn new(chunks: Vec<Chunk>) -> Self {
        Self::with_tools(chunks, &[])
    }

    /// An index over `chunks`, which hold the docs of `tools` (names, in
    /// config order) after kludge's own.
    pub(crate) fn with_tools(chunks: Vec<Chunk>, tools: &[String]) -> Self {
        Self::with_params(chunks, tools, RetrievalParams::default())
    }

    /// [`Self::with_tools`] ranking and packing by `params` (`slm recall`).
    pub(crate) fn with_params(
        chunks: Vec<Chunk>,
        tools: &[String],
        params: RetrievalParams,
    ) -> Self {
        let docs: Vec<String> = chunks.iter().map(Chunk::lexical_text).collect();
        let bm25 = Bm25::new(&docs);
        let qdocs: Vec<String> = chunks.iter().map(Chunk::question_text).collect();
        let qbm25 = Bm25::new(&qdocs);
        let sha = corpus_sha(&chunks);
        let mut questions: Vec<(String, Vec<usize>)> = Vec::new();
        let mut seen: HashMap<&str, usize> = HashMap::new();
        for (i, c) in chunks.iter().enumerate() {
            for q in &c.questions {
                match seen.get(q.as_str()) {
                    Some(&k) => questions[k].1.push(i),
                    None => {
                        seen.insert(q, questions.len());
                        questions.push((q.clone(), vec![i]));
                    }
                }
            }
        }
        drop(seen);
        Self {
            chunks,
            sha,
            params,
            qbm25,
            questions,
            bm25,
            vectors: OnceLock::new(),
            intro: excerpt_intro(tools),
        }
    }

    /// The vectors, once embedded or loaded.
    pub(crate) fn vectors(&self) -> Option<&Vec<Vec<f32>>> {
        self.vectors.get()
    }

    /// Install the vectors (one per [`Self::embed_texts`] text); `false`
    /// when the count is off.
    pub(crate) fn set_vectors(&self, v: Vec<Vec<f32>>) -> bool {
        v.len() == self.chunks.len() + self.questions.len() && self.vectors.set(v).is_ok()
    }

    /// What the embedder reads, in vector order: every chunk's heading and
    /// text, then each question once.
    pub(crate) fn embed_texts(&self) -> Vec<String> {
        let mut out: Vec<String> = self.chunks.iter().map(Chunk::indexed_text).collect();
        out.extend(self.questions.iter().map(|(q, _)| q.clone()));
        out
    }

    /// Embed every chunk and question with `embedder` on this thread and
    /// install the vectors (the CLI's way: `slm eval`, `slm dataset`, `slm
    /// bench`, `slm recall`).
    pub(crate) fn embed_now(&self, embedder: &dyn kludge_kg::Embedder) -> Result<(), String> {
        if let Some(why) = embedder.unavailable_reason() {
            return Err(why);
        }
        let texts = self.embed_texts();
        let mut out = Vec::with_capacity(texts.len());
        for t in &texts {
            out.push(embedder.embed(t)?);
        }
        self.set_vectors(out);
        Ok(())
    }

    /// A question's excerpts: [`Self::rank_for`] then [`Self::pack`] -
    /// what a live retrieved turn and the CLI's sets both call.
    /// `with_context`: the turn carries a selection / file / tab context.
    pub(crate) fn excerpts(
        &self,
        query: &str,
        query_vec: Option<&[f32]>,
        with_context: bool,
        budget: usize,
        adjust: &PackAdjust,
    ) -> Option<Packed> {
        self.pack(
            &self.rank_for(query, query_vec, with_context),
            budget,
            adjust,
        )
    }

    /// [`Self::rank_for`] a turn with nothing attached.
    pub(crate) fn rank(&self, query: &str, query_vec: Option<&[f32]>) -> Ranked {
        self.rank_for(query, query_vec, false)
    }

    /// Rank the corpus for `query`: BM25, fused with the cosine ranking of
    /// `query_vec` (a weighted sum of the normalized scores) when there is
    /// one and the vectors are in. `with_context`: the turn carries a
    /// selection / file, so a question of only general programming words
    /// is about that, not kludge ([`Ranked::skip`]).
    pub(crate) fn rank_for(
        &self,
        query: &str,
        query_vec: Option<&[f32]>,
        with_context: bool,
    ) -> Ranked {
        let (text_lex, best) = self.bm25.search(query);
        // The questions' score adds to the text's: every part of a section
        // gets its section's, so the text picks the part.
        let (q_lex, _) = self.qbm25.search(query);
        let mut sum: HashMap<usize, f32> = text_lex.into_iter().collect();
        for (i, s) in q_lex {
            *sum.entry(i).or_default() += self.params.question_weight * s;
        }
        let mut lex: Vec<(usize, f32)> = sum.into_iter().collect();
        lex.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.0.cmp(&b.0))
        });
        // A question made only of general programming words ("write unit
        // tests for this function") is not about kludge, however well a
        // guide happens to match it.
        let about = is_about_kludge(query, &|t| self.bm25.postings.contains_key(t));
        let relevance = match lex.first() {
            Some((_, s)) if best > 0.0 && about => s / best,
            _ => 0.0,
        };
        let skip = tokens(query).is_empty() || (with_context && !about);
        let vecs = self.vectors.get().zip(query_vec);
        let Some((vectors, q)) = vecs else {
            return Ranked {
                order: lex.into_iter().map(|(i, _)| i).collect(),
                relevance,
                semantic: false,
                skip,
            };
        };
        // A chunk scores its text's cosine or its best question's,
        // whichever is higher.
        let n = self.chunks.len();
        let mut best_cos: Vec<f32> = vectors[..n]
            .iter()
            .map(|v| kludge_agents::embeddings::cosine(q, v))
            .collect();
        for (k, (_, owners)) in self.questions.iter().enumerate() {
            let c = kludge_agents::embeddings::cosine(q, &vectors[n + k]);
            for &owner in owners {
                if c > best_cos[owner] {
                    best_cos[owner] = c;
                }
            }
        }
        let mut cos: Vec<(usize, f32)> = best_cos.into_iter().enumerate().collect();
        cos.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.0.cmp(&b.0))
        });
        // Score fusion over each list's top `FUSE_DEPTH`: BM25 over its
        // best, the cosine over the list's span; a chunk one list lacks
        // gets 0 from it.
        let lex_best = lex.first().map_or(0.0, |x| x.1).max(f32::EPSILON);
        let top_cos = cos.first().map_or(0.0, |x| x.1);
        let floor_cos = cos.last().map_or(0.0, |x| x.1);
        let span = (top_cos - floor_cos).max(f32::EPSILON);
        let mut fused: BTreeMap<usize, (f32, usize)> = BTreeMap::new();
        for (rank, (i, s)) in lex.iter().take(FUSE_DEPTH).enumerate() {
            let e = fused.entry(*i).or_insert((0.0, usize::MAX));
            e.0 += (1.0 - self.params.vec_weight) * s / lex_best;
            e.1 = rank;
        }
        for (i, c) in cos.iter().take(FUSE_DEPTH) {
            let e = fused.entry(*i).or_insert((0.0, usize::MAX));
            e.0 += self.params.vec_weight * (c - floor_cos) / span;
        }
        let mut order: Vec<(usize, f32, usize)> =
            fused.into_iter().map(|(i, (s, r))| (i, s, r)).collect();
        order.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.2.cmp(&b.2))
                .then(a.0.cmp(&b.0))
        });
        Ranked {
            order: order.into_iter().map(|(i, _, _)| i).collect(),
            relevance,
            semantic: true,
            skip,
        }
    }

    /// The excerpt attachment for a ranking: the best chunks whole, in
    /// order, until the next would take the body past `budget` estimated
    /// tokens (the intro counted); chunks already in the fixed prompt
    /// skipped. `None` for a skipped turn, under a relevance floor, or when
    /// nothing fits.
    pub(crate) fn pack(
        &self,
        ranked: &Ranked,
        budget: usize,
        adjust: &PackAdjust,
    ) -> Option<Packed> {
        let floor = self.params.floor;
        let wanted = !ranked.skip && ranked.relevance >= floor;
        if !wanted && adjust.include.is_none() {
            return None;
        }
        let intro = kludge_kg::est_tokens(&self.intro);
        if budget <= intro {
            return None;
        }
        let room = budget - intro;
        let cost = |i: usize| kludge_kg::est_tokens(&self.chunks[i].excerpt());
        let mut picked: Vec<usize> = Vec::new();
        let mut used = 0;
        if wanted {
            for &i in ranked.order.iter().take(FUSE_DEPTH) {
                if picked.len() >= self.params.max_excerpts {
                    break;
                }
                let c = &self.chunks[i];
                if c.in_system || adjust.exclude.contains(&i) {
                    continue;
                }
                let same = picked
                    .iter()
                    .filter(|&&p| self.chunks[p].source == c.source)
                    .count();
                if same >= self.params.max_per_section {
                    continue;
                }
                let t = cost(i);
                if used + t > room {
                    continue;
                }
                picked.push(i);
                used += t;
                // Its neighbours in the section, nearest first, while the
                // section's share and the budget hold.
                let same_section = |j: usize| {
                    self.chunks
                        .get(j)
                        .is_some_and(|d| d.source == c.source && d.heading == c.heading)
                };
                let (mut lo, mut hi, mut section) = (i, i, t);
                loop {
                    let mut grew = false;
                    for j in [hi + 1, lo.wrapping_sub(1)] {
                        if !same_section(j) || picked.contains(&j) || adjust.exclude.contains(&j) {
                            continue;
                        }
                        let tj = cost(j);
                        if section + tj > self.params.section_tokens || used + tj > room {
                            continue;
                        }
                        picked.push(j);
                        used += tj;
                        section += tj;
                        if j > hi {
                            hi = j;
                        } else {
                            lo = j;
                        }
                        grew = true;
                    }
                    if !grew {
                        break;
                    }
                }
            }
        }
        if let Some(inc) = adjust.include
            && !picked.contains(&inc)
            && !self.chunks[inc].in_system
        {
            let t = cost(inc);
            if t > room {
                return None;
            }
            // It replaces the lowest hits until it fits.
            while used + t > room || picked.len() >= self.params.max_excerpts {
                let Some(last) = picked.pop() else { break };
                used -= cost(last);
            }
            picked.push(inc);
        }
        if picked.is_empty() {
            return None;
        }
        // A section's parts together, in their order; sections best first.
        let mut ordered: Vec<usize> = Vec::with_capacity(picked.len());
        for &i in &picked {
            if ordered.contains(&i) {
                continue;
            }
            let c = &self.chunks[i];
            let mut group: Vec<usize> = picked
                .iter()
                .copied()
                .filter(|&j| {
                    self.chunks[j].source == c.source && self.chunks[j].heading == c.heading
                })
                .collect();
            group.sort_unstable();
            ordered.extend(group);
        }
        let picked = ordered;
        let mut body = self.intro.clone();
        for (k, &i) in picked.iter().enumerate() {
            if k > 0 {
                body.push('\n');
            }
            body.push_str(&self.chunks[i].excerpt());
        }
        let tokens = kludge_kg::est_tokens(&body);
        let lexical = if ranked.semantic {
            ""
        } else {
            ", lexical only"
        };
        // The local session finds the excerpts by this label (its second
        // look): `kludge_agents::local::is_help_excerpts`.
        let label = format!(
            "{} ({} excerpt{}, ~{tokens} tokens{lexical})",
            kludge_agents::local::HELP_EXCERPTS_LABEL,
            picked.len(),
            if picked.len() == 1 { "" } else { "s" }
        );
        Some(Packed {
            chunks: picked,
            attachment: Attachment::Text { label, body },
            tokens,
        })
    }
}

// ----------------------------------------------------------- the slot

/// The server's help index, built on first use (see the module docs).
pub(crate) struct HelpSlot {
    kv: Option<Arc<dyn KvStore>>,
    embedder: Arc<dyn kludge_kg::Embedder>,
    model_id: String,
    /// Live tab help, title -> `### sections` text (`Services::tab_help`).
    live: Mutex<HashMap<String, String>>,
    state: Mutex<SlotState>,
    builds: AtomicU32,
    /// `[[chat.help_docs]]` (`set_help_docs`: a swap, no I/O).
    docs: Mutex<Vec<kludge_config::HelpDocs>>,
    /// The tools' files as last read (held only while `index` reads them,
    /// on a turn's worker).
    reader: Mutex<DocsReader>,
    /// The last read's counts and the list they were read for.
    docs_status: Mutex<Option<(Vec<kludge_config::HelpDocs>, Vec<ToolCount>)>>,
    /// Doc files read from disk so far (an unchanged file is not re-read).
    reads: AtomicU32,
    /// Tests: the threads that read doc files, and a gate held before any
    /// doc file is touched.
    #[cfg(test)]
    read_threads: Mutex<Vec<String>>,
    #[cfg(test)]
    read_gate: Mutex<Option<Arc<(Mutex<bool>, std::sync::Condvar)>>>,
}

#[derive(Default)]
struct SlotState {
    index: Option<Arc<HelpIndex>>,
    live_key: String,
    /// An embedding thread runs for `index`.
    embedding: bool,
    /// The last embedding run failed (the embedder down): not before
    /// then again.
    retry_after: Option<std::time::Instant>,
}

/// How long after a failed embedding run the next turn tries again.
const EMBED_RETRY: std::time::Duration = std::time::Duration::from_secs(300);

impl HelpSlot {
    /// A slot over `kv` (the vector cache; `None`: no cache) embedding
    /// with `embedder`, whose vectors are keyed by `model_id`.
    pub(crate) fn new(
        kv: Option<Arc<dyn KvStore>>,
        embedder: Arc<dyn kludge_kg::Embedder>,
        model_id: String,
    ) -> Arc<Self> {
        Arc::new(Self {
            kv,
            embedder,
            model_id,
            live: Mutex::new(HashMap::new()),
            state: Mutex::new(SlotState::default()),
            builds: AtomicU32::new(0),
            docs: Mutex::new(Vec::new()),
            reader: Mutex::new(DocsReader::default()),
            docs_status: Mutex::new(None),
            reads: AtomicU32::new(0),
            #[cfg(test)]
            read_threads: Mutex::new(Vec::new()),
            #[cfg(test)]
            read_gate: Mutex::new(None),
        })
    }

    /// Take `[[chat.help_docs]]` (`ChatPane::new` / `sync_config`): a swap,
    /// no I/O - the files are read by the next retrieved turn's `index`.
    pub(crate) fn set_help_docs(&self, docs: &[kludge_config::HelpDocs]) {
        *self.docs.lock().unwrap_or_else(|e| e.into_inner()) = docs.to_vec();
    }

    /// `kludge server status`'s help-docs line: `None` with no
    /// `[[chat.help_docs]]`; `help docs: not read yet` until a retrieved
    /// turn read the current list; else the last read's counts.
    pub(crate) fn docs_status(&self) -> Option<String> {
        let docs = self.docs.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if docs.is_empty() {
            return None;
        }
        let st = self.docs_status.lock().unwrap_or_else(|e| e.into_inner());
        Some(match st.as_ref() {
            Some((read_for, counts)) if *read_for == docs => docs_status_line(counts),
            _ => "help docs: not read yet".to_string(),
        })
    }

    /// Doc files read from disk so far (tests).
    #[cfg(test)]
    pub(crate) fn read_count(&self) -> u32 {
        self.reads.load(Ordering::Relaxed)
    }

    /// The threads doc files were read on (tests).
    #[cfg(test)]
    pub(crate) fn read_threads(&self) -> Vec<String> {
        self.read_threads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Hold every doc read until `gate` opens (tests).
    #[cfg(test)]
    pub(crate) fn gate_reads(&self, gate: Arc<(Mutex<bool>, std::sync::Condvar)>) {
        *self.read_gate.lock().unwrap_or_else(|e| e.into_inner()) = Some(gate);
    }

    /// Read the configured tools' docs (stat each file, re-read the
    /// changed ones): their text and a key that moves with any change.
    /// Blocking I/O - only `index`, on a turn's worker.
    fn read_docs(&self) -> (Vec<ToolText>, String) {
        let docs = self.docs.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if docs.is_empty() {
            *self.docs_status.lock().unwrap_or_else(|e| e.into_inner()) = None;
            return (Vec::new(), String::new());
        }
        #[cfg(test)]
        {
            let gate = self
                .read_gate
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            if let Some(g) = gate {
                let open = g.0.lock().unwrap_or_else(|e| e.into_inner());
                let _ =
                    g.1.wait_timeout_while(open, std::time::Duration::from_secs(60), |o| !*o);
            }
        }
        let read = self
            .reader
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .read(&docs);
        if read.fresh > 0 {
            self.reads.fetch_add(read.fresh, Ordering::Relaxed);
            #[cfg(test)]
            self.read_threads
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(std::thread::current().name().unwrap_or("?").to_string());
        }
        for p in &read.problems {
            log(p);
        }
        *self.docs_status.lock().unwrap_or_else(|e| e.into_inner()) = Some((docs, read.counts));
        (read.tools, read.key)
    }

    /// The embedder's model id (the cache key's second half): the
    /// embedder's current `<backend>:<model>` - it follows a
    /// reconfigured client - else the id the slot was built with.
    pub(crate) fn model_id(&self) -> String {
        self.embedder
            .name()
            .map(|(b, m)| format!("{b}:{m}"))
            .unwrap_or_else(|| self.model_id.clone())
    }

    /// Take the live tab help (`note_tab_help` calls it when a tab is
    /// built). Cheap: the next retrieved turn rebuilds when it changed.
    pub(crate) fn set_live(&self, known: &HashMap<String, String>) {
        *self.live.lock().unwrap_or_else(|e| e.into_inner()) = known.clone();
    }

    /// Whether any index exists yet (tests).
    #[cfg(test)]
    pub(crate) fn is_built(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .index
            .is_some()
    }

    /// Indexes built so far (tests).
    #[cfg(test)]
    pub(crate) fn build_count(&self) -> u32 {
        self.builds.load(Ordering::Relaxed)
    }

    /// A hash of the live tab help (what the corpus was built from).
    fn live_key(live: &HashMap<String, String>) -> String {
        let mut keys: Vec<(&String, &String)> = live.iter().collect();
        keys.sort();
        let mut h = Sha256::new();
        for (t, text) in keys {
            h.update(t.as_bytes());
            h.update([0]);
            h.update(text.as_bytes());
            h.update([1]);
        }
        format!("{:x}", h.finalize())
    }

    /// The index for a turn: the current one, or one built now from the
    /// corpus (BM25 at once, on the caller's thread - a turn's worker);
    /// its vectors loaded from the cache, else embedded on a
    /// `kludge-help-index` thread meanwhile.
    pub(crate) fn index(self: &Arc<Self>) -> Arc<HelpIndex> {
        let live = self.live.lock().unwrap_or_else(|e| e.into_inner()).clone();
        // The tools' docs: stat every file, re-read the changed ones (disk
        // wins: an edited doc is in this turn's index).
        let (tools, docs_key) = self.read_docs();
        // The model is part of the key: another model's vectors are
        // never reused, in memory or from the cache.
        let model = self.model_id();
        let key = format!("{}:{docs_key}:{model}", Self::live_key(&live));
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ix) = st.index.clone()
            && st.live_key == key
        {
            // Vectors missing and nothing embedding them (the embedder was
            // down): try again, at most every `EMBED_RETRY`.
            let due = st
                .retry_after
                .is_none_or(|t| std::time::Instant::now() >= t);
            if ix.vectors().is_none() && !st.embedding && due {
                st.embedding = true;
                drop(st);
                self.spawn_embed(ix.clone(), None);
            }
            return ix;
        }
        let previous = st
            .index
            .take()
            .filter(|_| st.live_key.ends_with(&format!(":{model}")));
        let mut chunks = corpus_chunks(&live);
        chunks.extend(tool_chunks(&tools));
        let names: Vec<String> = tools.iter().map(|t| t.name.clone()).collect();
        let ix = HelpIndex::with_tools(chunks, &names);
        st.live_key = key;
        // Live sections the same as the shipped ones (the usual case): the
        // corpus did not change, nor do its vectors (or their build).
        if let Some(p) = previous
            .as_ref()
            .filter(|p| p.sha == ix.sha && p.intro == ix.intro)
        {
            st.index = Some(p.clone());
            return p.clone();
        }
        let ix = Arc::new(ix);
        self.builds.fetch_add(1, Ordering::Relaxed);
        st.index = Some(ix.clone());
        st.retry_after = None;
        let load = !self.load_vectors(&ix);
        if load {
            st.embedding = true;
        }
        drop(st);
        if load {
            self.spawn_embed(ix.clone(), previous);
        }
        ix
    }

    /// An embedding run for `ix` ended (`ok`: its vectors are in).
    fn embed_done(&self, ix: &Arc<HelpIndex>, ok: bool) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.index.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, ix)) {
            st.embedding = false;
            st.retry_after = (!ok).then(|| std::time::Instant::now() + EMBED_RETRY);
        }
    }

    fn cache_key(&self, sha: &str) -> String {
        format!("{sha}:{}", self.model_id())
    }

    fn load_vectors(&self, ix: &HelpIndex) -> bool {
        let Some(kv) = &self.kv else { return false };
        let Ok(Some(blob)) = kv.get(VECTORS_TABLE, self.cache_key(&ix.sha).as_bytes()) else {
            return false;
        };
        decode_vectors(&blob).is_some_and(|v| ix.set_vectors(v))
    }

    fn spawn_embed(self: &Arc<Self>, ix: Arc<HelpIndex>, previous: Option<Arc<HelpIndex>>) {
        if self.embedder.unavailable_reason().is_some() {
            self.embed_done(&ix, false);
            return;
        }
        let me = self.clone();
        let ix2 = ix.clone();
        let spawned = std::thread::Builder::new()
            .name("kludge-help-index".into())
            .spawn(move || {
                me.embed_all(&ix2, previous.as_deref());
                me.embed_done(&ix2, ix2.vectors().is_some());
            });
        if let Err(e) = spawned {
            self.embed_done(&ix, false);
            log(&format!("help index: thread: {e}"));
        }
    }

    fn embed_all(&self, ix: &HelpIndex, previous: Option<&HelpIndex>) {
        // Texts the previous corpus had, word for word (a chunk's heading
        // and text, a question), keep their vector.
        let mut reuse: HashMap<String, &Vec<f32>> = HashMap::new();
        if let Some(p) = previous
            && let Some(pv) = p.vectors()
        {
            for (t, v) in p.embed_texts().into_iter().zip(pv) {
                reuse.insert(t, v);
            }
        }
        let texts = ix.embed_texts();
        let mut out = Vec::with_capacity(texts.len());
        for t in &texts {
            if let Some(v) = reuse.get(t) {
                out.push((*v).clone());
                continue;
            }
            match self.embedder.embed(t) {
                Ok(v) => {
                    out.push(v);
                }
                Err(e) => {
                    log(&format!("help index: embedding failed, lexical only: {e}"));
                    return;
                }
            }
        }
        let blob = encode_vectors(&out);
        if let Some(kv) = &self.kv {
            let key = self.cache_key(&ix.sha);
            let _ = kv.put(VECTORS_TABLE, key.as_bytes(), &blob);
            // Keep this corpus's blob and the shipped corpus's (what a
            // restart starts from); drop the rest.
            let shipped = self.cache_key(&shipped_sha());
            if let Ok(keys) = kv.iter_keys(VECTORS_TABLE, 0, usize::MAX) {
                for k in keys {
                    if k != key.as_bytes() && k != shipped.as_bytes() {
                        let _ = kv.delete(VECTORS_TABLE, &k);
                    }
                }
            }
        }
        // Last: a turn that sees the vectors finds the cache written too.
        ix.set_vectors(out);
    }

    /// The excerpts for `query` at `budget` estimated tokens (`query_vec`:
    /// the turn's embedding when the router already made one with the same
    /// model; `with_context`: the turn carries a selection / file / tab
    /// context), with the index they came from (the sources line reads its
    /// chunks). Embeds the query when the vectors are in: call on a worker,
    /// never under the chat lock.
    pub(crate) fn excerpts(
        self: &Arc<Self>,
        query: &str,
        query_vec: Option<Vec<f32>>,
        with_context: bool,
        budget: usize,
    ) -> Option<(Packed, Arc<HelpIndex>)> {
        let ix = self.index();
        let qv = if ix.vectors().is_some() {
            query_vec.or_else(|| self.embedder.embed(query).ok())
        } else {
            None
        };
        ix.excerpts(
            query,
            qv.as_deref(),
            with_context,
            budget,
            &PackAdjust::default(),
        )
        .map(|p| (p, ix.clone()))
    }
}

/// A line for the server log: stderr when it is not a terminal (the
/// daemon's log file; standalone draws on the terminal, so nothing).
fn log(msg: &str) {
    use std::io::IsTerminal;
    if !std::io::stderr().is_terminal() && !cfg!(test) {
        eprintln!("{msg}");
    }
}

/// The shipped corpus's hash (no live tab help).
fn shipped_sha() -> String {
    static SHA: OnceLock<String> = OnceLock::new();
    SHA.get_or_init(|| corpus_sha(&corpus_chunks(&HashMap::new())))
        .clone()
}

const BLOB_MAGIC: &[u8; 4] = b"KHV1";

/// `KHV1`, dimension and count (u32 LE), then the floats (f32 LE).
fn encode_vectors(v: &[Vec<f32>]) -> Vec<u8> {
    let dim = v.first().map_or(0, Vec::len);
    let mut out = Vec::with_capacity(12 + v.len() * dim * 4);
    out.extend_from_slice(BLOB_MAGIC);
    out.extend_from_slice(&(dim as u32).to_le_bytes());
    out.extend_from_slice(&(v.len() as u32).to_le_bytes());
    for row in v {
        for x in row {
            out.extend_from_slice(&x.to_le_bytes());
        }
    }
    out
}

fn decode_vectors(b: &[u8]) -> Option<Vec<Vec<f32>>> {
    if b.len() < 12 || &b[..4] != BLOB_MAGIC {
        return None;
    }
    let dim = u32::from_le_bytes(b[4..8].try_into().ok()?) as usize;
    let n = u32::from_le_bytes(b[8..12].try_into().ok()?) as usize;
    if dim == 0 || b.len() != 12 + n * dim * 4 {
        return None;
    }
    let mut out = Vec::with_capacity(n);
    for r in 0..n {
        let row: Vec<f32> = (0..dim)
            .map(|k| {
                let o = 12 + (r * dim + k) * 4;
                f32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
            })
            .collect();
        out.push(row);
    }
    Some(out)
}

#[cfg(test)]
#[path = "help_corpus_tests.rs"]
pub(crate) mod tests;
