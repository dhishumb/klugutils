//! The chat's help corpus for `help = "retrieved"` agents (the local
//! model): what a turn retrieves from instead of carrying the whole key
//! reference (docs/plans/local-chat.md, decisions 1-5).
//!
//! - **The corpus** is shipped in the binary: the key reference
//!   (`help_reference.md`, generated and checked by
//!   `app::help_reference_tests::help_reference_is_current`) and the user
//!   guides (`docs/guides/*.md`). Sections of tabs this build lacks are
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

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use kludge_storage::KvStore;
use kludge_tab_api::Attachment;
use sha2::{Digest, Sha256};

/// The shipped key reference (every tab of the default build).
pub(crate) const HELP_REFERENCE: &str = include_str!("help_reference.md");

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
        "docs/guides/env.md",
        include_str!("../../../docs/guides/env.md"),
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
        "docs/guides/http.md",
        include_str!("../../../docs/guides/http.md"),
    ),
    (
        "docs/guides/indexing.md",
        include_str!("../../../docs/guides/indexing.md"),
    ),
    (
        "docs/guides/keybindings.md",
        include_str!("../../../docs/guides/keybindings.md"),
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
const CORPUS_VERSION: &str = "help-corpus-1";

/// Most bindings in one key-table chunk.
pub(crate) const MAX_BINDINGS: usize = 25;
/// About how many words a guide chunk holds before it is split.
pub(crate) const CHUNK_WORDS: usize = 180;

/// The KV table holding the corpus vectors.
pub(crate) const VECTORS_TABLE: &str = "chat/help_vectors";

/// The relevance floor: a turn's best lexical hit must reach this share
/// of what its query could score at most, or no excerpt goes.
pub(crate) const RELEVANCE_FLOOR: f32 = 0.3;

/// How deep each ranked list goes into the fusion.
const FUSE_DEPTH: usize = 40;
/// The vector side's weight in the fusion (`1 - VEC_WEIGHT` is the
/// lexical side's): key questions name keys and words the reference
/// uses, so BM25 leads and the vectors lift the paraphrases it misses.
const VEC_WEIGHT: f32 = 0.3;
/// The most chunks one turn's excerpts may hold.
const MAX_EXCERPTS: usize = 8;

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
const TAB_LINES: &[(&str, &str, char, &str)] = &[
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
        "Valkey / S3 / DynamoDB / Vault browser over the active profile's credentials",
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
            top = strip_tab_number(h).to_string();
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
fn tab_key_of_title(title: &str) -> Option<&'static str> {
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
fn tabs_not_in_build(in_build: &dyn Fn(&str) -> bool) -> Vec<&'static str> {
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
fn guide_in_build(path: &str, in_build: &dyn Fn(&str) -> bool) -> bool {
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
}

impl Chunk {
    /// The source as an excerpt header names it: `ref` or the guide path.
    fn short_source(&self) -> &str {
        self.guide.unwrap_or("ref")
    }

    fn excerpt(&self) -> String {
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
}

/// The corpus this build answers from: the shipped reference (tabs not in
/// this build dropped; a tab in `live` - title -> its `### sections` text,
/// `Services::tab_help` - replaced by its live sections), then the guides.
pub(crate) fn corpus_chunks(live: &HashMap<String, String>) -> Vec<Chunk> {
    corpus_chunks_in(live, &this_build)
}

/// What this build has: a `[ui] tabs` key, or `db` (the Notes tab's DB
/// view).
fn this_build(key: &str) -> bool {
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
                    ref_chunks(&secs, &mut out);
                    done_live.push(title.to_string());
                }
                None => ref_chunks(&sections[i..j], &mut out),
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
        ref_chunks(&secs, &mut out);
    }
    let missing = tabs_not_in_build(in_build);
    for (path, text) in GUIDES {
        if guide_in_build(path, in_build) {
            guide_chunks(path, text, &missing, &mut out);
        }
    }
    out
}

fn ref_chunks(sections: &[RefSection], out: &mut Vec<Chunk>) {
    for s in sections {
        if s.lines.is_empty() {
            continue;
        }
        let heading = format!("{} > {}", s.top, s.title);
        let parts: Vec<&[String]> = s.lines.chunks(MAX_BINDINGS).collect();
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

fn guide_chunks(path: &'static str, text: &str, missing: &[&str], out: &mut Vec<Chunk>) {
    // (heading path, body lines) per section, fences respected.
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
    if title.is_empty() {
        // No `# title` (env.md): the file's name.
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
        let names_missing = hpath.iter().any(|h| {
            missing.iter().any(|t| {
                let low = h.to_ascii_lowercase();
                let t = t.to_ascii_lowercase();
                low.contains(&format!("{t} tab")) || low.contains(&format!("{t} view"))
            })
        });
        if names_missing {
            continue;
        }
        let heading = hpath.join(" > ");
        let last = hpath.last().cloned().unwrap_or_default();
        let parts = split_words(&lines, CHUNK_WORDS);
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
            });
        }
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
        chunks
            .iter()
            .enumerate()
            .filter(|(_, c)| c.guide == Some(path.trim()))
            .filter(|(_, c)| c.path.last().is_some_and(|l| l.trim() == h))
            .map(|(i, _)| i)
            .collect()
    } else {
        return Err(format!(
            "`{src}` is neither `docs/guides/<file>.md#<heading>` nor `ref:<tab> tab > <section>`"
        ));
    };
    if hits.is_empty() {
        return Err(format!(
            "`{src}` names no section of the shipped reference or guides"
        ));
    }
    Ok(hits)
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
fn stem(w: &str) -> String {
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
fn query_terms(query: &str) -> Vec<(String, f32)> {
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
        let mut scores: HashMap<u32, f32> = HashMap::new();
        let mut best = 0.0;
        let max_idf = self.idf(0);
        for (t, w) in query_terms(query) {
            let own = w >= 1.0;
            let Some(post) = self.postings.get(&t) else {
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
    bm25: Bm25,
    vectors: OnceLock<Vec<Vec<f32>>>,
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

impl HelpIndex {
    pub(crate) fn new(chunks: Vec<Chunk>) -> Self {
        let docs: Vec<String> = chunks.iter().map(Chunk::lexical_text).collect();
        let bm25 = Bm25::new(&docs);
        let sha = corpus_sha(&chunks);
        Self {
            chunks,
            sha,
            bm25,
            vectors: OnceLock::new(),
        }
    }

    /// The vectors, once embedded or loaded.
    pub(crate) fn vectors(&self) -> Option<&Vec<Vec<f32>>> {
        self.vectors.get()
    }

    /// Install the vectors (one per chunk); `false` when the count is off.
    pub(crate) fn set_vectors(&self, v: Vec<Vec<f32>>) -> bool {
        v.len() == self.chunks.len() && self.vectors.set(v).is_ok()
    }

    /// Embed every chunk with `embedder` on this thread and install the
    /// vectors (the CLI's way: `slm eval`, `slm dataset`, `slm bench`).
    pub(crate) fn embed_now(&self, embedder: &dyn kludge_kg::Embedder) -> Result<(), String> {
        if let Some(why) = embedder.unavailable_reason() {
            return Err(why);
        }
        let mut out = Vec::with_capacity(self.chunks.len());
        for c in &self.chunks {
            out.push(embedder.embed(&c.indexed_text())?);
        }
        self.set_vectors(out);
        Ok(())
    }

    /// A question's excerpts: [`Self::rank`] then [`Self::pack`] - what a
    /// live retrieved turn and the CLI's sets both call.
    pub(crate) fn excerpts(
        &self,
        query: &str,
        query_vec: Option<&[f32]>,
        budget: usize,
        adjust: &PackAdjust,
    ) -> Option<Packed> {
        self.pack(&self.rank(query, query_vec), budget, adjust)
    }

    /// Rank the corpus for `query`: BM25, fused with the cosine ranking of
    /// `query_vec` (a weighted sum of the normalized scores) when there is
    /// one and the vectors are in.
    pub(crate) fn rank(&self, query: &str, query_vec: Option<&[f32]>) -> Ranked {
        let (lex, best) = self.bm25.search(query);
        // A question made only of general programming words ("write unit
        // tests for this function") is not about kludge, however well a
        // guide happens to match it.
        let relevance = match lex.first() {
            Some((_, s))
                if best > 0.0
                    && is_about_kludge(query, &|t| self.bm25.postings.contains_key(t)) =>
            {
                s / best
            }
            _ => 0.0,
        };
        let vecs = self.vectors.get().zip(query_vec);
        let Some((vectors, q)) = vecs else {
            return Ranked {
                order: lex.into_iter().map(|(i, _)| i).collect(),
                relevance,
                semantic: false,
            };
        };
        let mut cos: Vec<(usize, f32)> = vectors
            .iter()
            .enumerate()
            .map(|(i, v)| (i, kludge_agents::embeddings::cosine(q, v)))
            .collect();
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
            e.0 += (1.0 - VEC_WEIGHT) * s / lex_best;
            e.1 = rank;
        }
        for (i, c) in cos.iter().take(FUSE_DEPTH) {
            let e = fused.entry(*i).or_insert((0.0, usize::MAX));
            e.0 += VEC_WEIGHT * (c - floor_cos) / span;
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
        }
    }

    /// The excerpt attachment for a ranking: the best chunks whole, in
    /// order, until the next would take the body past `budget` estimated
    /// tokens (the intro counted); chunks already in the fixed prompt
    /// skipped. `None` under the relevance floor or when nothing fits.
    pub(crate) fn pack(
        &self,
        ranked: &Ranked,
        budget: usize,
        adjust: &PackAdjust,
    ) -> Option<Packed> {
        if ranked.relevance < RELEVANCE_FLOOR && adjust.include.is_none() {
            return None;
        }
        let intro = kludge_kg::est_tokens(EXCERPT_INTRO);
        if budget <= intro {
            return None;
        }
        let room = budget - intro;
        let cost = |i: usize| kludge_kg::est_tokens(&self.chunks[i].excerpt());
        let mut picked: Vec<usize> = Vec::new();
        let mut used = 0;
        if ranked.relevance >= RELEVANCE_FLOOR {
            for &i in ranked.order.iter().take(FUSE_DEPTH) {
                if picked.len() >= MAX_EXCERPTS {
                    break;
                }
                let c = &self.chunks[i];
                if c.in_system || adjust.exclude.contains(&i) {
                    continue;
                }
                let t = cost(i);
                if used + t <= room {
                    picked.push(i);
                    used += t;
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
            while used + t > room || picked.len() >= MAX_EXCERPTS {
                let Some(last) = picked.pop() else { break };
                used -= cost(last);
            }
            picked.push(inc);
        }
        if picked.is_empty() {
            return None;
        }
        let mut body = String::from(EXCERPT_INTRO);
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
        let label = format!(
            "kludge reference ({} excerpt{}, ~{tokens} tokens{lexical})",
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
        })
    }

    /// The embedder's model id (the cache key's second half).
    pub(crate) fn model_id(&self) -> &str {
        &self.model_id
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
        let key = Self::live_key(&live);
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
        let previous = st.index.take();
        let ix = HelpIndex::new(corpus_chunks(&live));
        st.live_key = key;
        // Live sections the same as the shipped ones (the usual case): the
        // corpus did not change, nor do its vectors (or their build).
        if let Some(p) = previous.as_ref().filter(|p| p.sha == ix.sha) {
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
        format!("{sha}:{}", self.model_id)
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
        // Chunks the previous corpus had, word for word, keep their vector.
        let mut reuse: HashMap<(&str, &str), &Vec<f32>> = HashMap::new();
        if let Some(p) = previous
            && let Some(pv) = p.vectors()
        {
            for (c, v) in p.chunks.iter().zip(pv) {
                reuse.insert((c.heading.as_str(), c.text.as_str()), v);
            }
        }
        let mut out = Vec::with_capacity(ix.chunks.len());
        for c in &ix.chunks {
            if let Some(v) = reuse.get(&(c.heading.as_str(), c.text.as_str())) {
                out.push((*v).clone());
                continue;
            }
            match self.embedder.embed(&c.indexed_text()) {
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

    /// The excerpt attachment for `query` at `budget` estimated tokens
    /// (`query_vec`: the turn's embedding when the router already made
    /// one with the same model). Embeds the query when the vectors are
    /// in: call on a worker, never under the chat lock.
    pub(crate) fn excerpts(
        self: &Arc<Self>,
        query: &str,
        query_vec: Option<Vec<f32>>,
        budget: usize,
    ) -> Option<Attachment> {
        let ix = self.index();
        let qv = if ix.vectors().is_some() {
            query_vec.or_else(|| self.embedder.embed(query).ok())
        } else {
            None
        };
        ix.excerpts(query, qv.as_deref(), budget, &PackAdjust::default())
            .map(|p| p.attachment)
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
