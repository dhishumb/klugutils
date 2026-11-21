//! The key search (docs/plans/help-search.md): keybindings and commands
//! from an index, no model. `kludge keys <query>` prints the best ones,
//! and a help question to a `help = "search"` agent (the default for
//! `kind = "local"`) is answered by them with no model call.
//!
//! - **Entries** ([`KeyEntry`]): the shipped corpus (`help_corpus`'s key
//!   reference and guides) cut to one entry per key line - every `` -
//!   `key` - what `` (or `` - `key`: what ``) line, every table row whose
//!   first cell is backticked, every `kludge ...` line of a fenced block
//!   (its `# comment` the description) - plus every CLI verb of the
//!   areas' `VERBS` tables (what the shell completions read) as `kludge
//!   <area> <verb> ...` with its description. Sections of tabs the build
//!   lacks are dropped, as the corpus drops them. The question index
//!   (`help-queries.jsonl`, the train guides' sourced questions) adds its
//!   phrasings to the entries of the section it names.
//! - **Ranking** ([`KeyIndex::rank`]): BM25 over key + description +
//!   section (backticked keys whole tokens; the questions a second field
//!   at [`QUESTION_WEIGHT`]), the cosine of the shared embedder's vectors
//!   (the BGE query prefix when the model is BGE), a weighted fusion of
//!   the two; an exact key (`kludge keys gc`) goes first.
//! - **Vectors** live in the vector table [`KEYS_TABLE`] (`help/keys`):
//!   one row per distinct entry text (the id is its hash, so a corpus
//!   change embeds only the new texts), its model recorded in `vec/meta`
//!   like every vector table's, the corpus hash in the KV
//!   [`KEYS_META`]. A stale or missing table is rebuilt on first use: by
//!   the server on a `kludge-help-keys` thread (the search is text only
//!   meanwhile), by the CLI in its own process. While vectors are
//!   unavailable a search says so (`vectors unavailable: <reason>; text
//!   matches only`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use kludge_storage::{KvStore, VectorRow, VectorStore};
use sha2::{Digest, Sha256};

use crate::help_corpus::{self, Bm25};

/// The vector table holding the entries' vectors.
pub(crate) const KEYS_TABLE: &str = "help/keys";
/// KV table: `keys` -> the corpus hash the vectors were built for.
pub(crate) const KEYS_META: &str = "help/meta";
const META_KEY: &[u8] = b"keys";

/// Bump when the entries or their texts change shape: the hash (and so
/// the table's check) moves with it.
const KEYS_VERSION: &str = "help-keys-1";

/// The entry vectors' weight in the fusion (the lexical side gets what
/// the two vector weights leave). The four tunables are the middle of the
/// plateau `measure_key_search`'s sweep found (BGE small, 2026-11-10).
pub(crate) const VEC_WEIGHT: f32 = 0.2;
/// The questions' BM25 score's weight against the entry text's.
pub(crate) const QUESTION_WEIGHT: f32 = 0.5;
/// The question index's vector weight in the fusion.
pub(crate) const QVEC_WEIGHT: f32 = 0.1;
/// How deep each ranked list goes into the fusion.
const FUSE_DEPTH: usize = 60;
/// How many cosines a query reads from the table.
const VEC_K: usize = 1000;
/// Rows embedded per store write while the table is built.
const BATCH: usize = 64;
/// A failed embed during a build is tried again after each of these
/// pauses (a shared HTTP embedder busy with a long generation answers
/// late, and `[router.embeddings] timeout_ms` is a routing budget).
const EMBED_RETRY: [Duration; 2] = [Duration::from_millis(500), Duration::from_secs(2)];

/// BGE's query instruction: a short query against passages.
pub(crate) const BGE_QUERY_PREFIX: &str =
    "Represent this sentence for searching relevant passages: ";

/// The entries a chat answer shows.
pub(crate) const CHAT_HITS: usize = 5;

/// A user's word -> words the entries use for it (at half weight, on top
/// of `help_corpus`'s list): "make the database file smaller" should meet
/// "Shrink the database file".
const KEY_SYNONYMS: &[(&str, &[&str])] = &[
    ("smaller", &["shrink", "compact"]),
    ("shrink", &["compact"]),
    ("database", &["db", "store"]),
    ("db", &["database"]),
    ("stop", &["cancel"]),
    ("kill", &["end", "cancel"]),
    ("hide", &["mask", "secret"]),
    ("laptop", &["machine"]),
    ("computer", &["machine"]),
    ("setup", &["config"]),
];

/// One keybinding or command.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct KeyEntry {
    /// `zM`, `<leader> r d`, `kludge db compact [table]`.
    pub key: String,
    /// What it does (may be empty: a table row with only the key).
    pub what: String,
    /// `Editor`, `Git`, `Global`, `CLI`, or a guide's name (`Chat`).
    pub tab: String,
    /// The `[ui] tabs` key of `tab`, when it is a tab.
    pub tab_key: Option<&'static str>,
    /// The section, as shown: `Folding`, `kludge db`.
    pub section: String,
    /// Where it is: `ref:Editor tab > Editor - folding`,
    /// `docs/guides/db.md#From a shell: ...`, `cli:kludge db`.
    pub source: String,
    /// The headings around it, for the embedded text.
    pub context: String,
    /// Users' questions about its section (the question index).
    pub questions: Vec<String>,
}

impl KeyEntry {
    /// What the embedder reads: the description and where it is.
    pub(crate) fn embed_text(&self) -> String {
        let what = if self.what.is_empty() {
            &self.key
        } else {
            &self.what
        };
        format!("{what} ({})", self.context)
    }

    /// What BM25 reads: the key (whole, and its words), the description,
    /// the section and the tab.
    fn lexical_text(&self) -> String {
        // A command's words, not its flags and placeholders (`--repo` is
        // no reason to match "repo").
        let key = if self.key.starts_with("kludge ") || self.key.starts_with("kl ") {
            command_words(&self.key)
        } else {
            self.key.clone()
        };
        format!(
            "`{k}` {k}\n{}\n{}\n{} {}",
            self.what,
            self.section,
            self.context,
            self.tab,
            k = key
        )
    }

    /// `(Editor > Folding)`.
    pub(crate) fn place(&self) -> String {
        format!("({} > {})", self.tab, self.section)
    }

    /// The vector row's id: the hash of [`Self::embed_text`].
    pub(crate) fn id(&self) -> String {
        text_id(&self.embed_text())
    }

    /// The entry as a chat answer line: `` `zM` - Fold all (Editor >
    /// Folding) ``.
    pub(crate) fn chat_line(&self) -> String {
        let key = if self.key.contains('`') {
            format!("`` {} ``", self.key)
        } else {
            format!("`{}`", self.key)
        };
        if self.what.is_empty() {
            format!("{key} {}", self.place())
        } else {
            format!("{key} - {} {}", self.what, self.place())
        }
    }
}

/// A command's literal words: `kludge db compact [table]` -> `kludge db
/// compact`.
fn command_words(cmd: &str) -> String {
    cmd.split_whitespace()
        .take_while(|w| !w.starts_with(['<', '[', '-', '(', '{', '>', '|']))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A question's vector id (never an entry text's).
fn question_id(q: &str) -> String {
    text_id(&format!("question\n{q}"))
}

fn text_id(text: &str) -> String {
    let h = Sha256::digest(text.as_bytes());
    h[..8].iter().map(|b| format!("{b:02x}")).collect()
}

/// The keys one entry's key names, whitespace collapsed: `zo / zc` ->
/// `zo`, `zc`; `<leader> <leader> e / g` -> `<leader> <leader> e`,
/// `<leader> <leader> g` (a one-word alternative after a longer first
/// one shares its prefix); `gc{motion}` is `gc` too.
pub(crate) fn key_alternatives(key: &str) -> Vec<String> {
    let flat = key.replace(" | ", " / ").replace(", ", " / ");
    let parts: Vec<Vec<&str>> = flat
        .split(" / ")
        .map(|p| p.split_whitespace().collect::<Vec<_>>())
        .filter(|p| !p.is_empty())
        .collect();
    let Some(first) = parts.first().cloned() else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        let alt = if i > 0 && p.len() == 1 && first.len() > 1 {
            let mut v: Vec<&str> = first[..first.len() - 1].to_vec();
            v.push(p[0]);
            v.join(" ")
        } else {
            p.join(" ")
        };
        // `gc{motion}` -> `gc`.
        let bare = match (alt.find('{'), alt.ends_with('}')) {
            (Some(i), true) if i > 0 => Some(alt[..i].trim_end().to_string()),
            _ => None,
        };
        for a in std::iter::once(alt).chain(bare) {
            if !out.contains(&a) {
                out.push(a);
            }
        }
    }
    let whole = key.split_whitespace().collect::<Vec<_>>().join(" ");
    if !out.contains(&whole) {
        out.push(whole);
    }
    out
}

// ------------------------------------------------------------ entries

/// The text of `s` with its backtick spans opened: `` `zR` / `zM` `` ->
/// `zR / zM`, ``` `` ` `` ``` -> `` ` ``.
pub(crate) fn unticks(s: &str) -> String {
    let b: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] != '`' {
            out.push(b[i]);
            i += 1;
            continue;
        }
        let mut n = 0;
        while i + n < b.len() && b[i + n] == '`' {
            n += 1;
        }
        // The closing run of exactly `n` backticks.
        let mut j = i + n;
        let mut close = None;
        while j < b.len() {
            if b[j] == '`' {
                let mut m = 0;
                while j + m < b.len() && b[j + m] == '`' {
                    m += 1;
                }
                if m == n {
                    close = Some(j);
                    break;
                }
                j += m;
            } else {
                j += 1;
            }
        }
        match close {
            Some(c) => {
                let inner: String = b[i + n..c].iter().collect();
                let inner = if n > 1 {
                    inner.trim().to_string()
                } else {
                    inner
                };
                out.push_str(&inner);
                i = c + n;
            }
            None => {
                out.extend(std::iter::repeat_n('`', n));
                i += n;
            }
        }
    }
    out
}

/// A list line's key and what: `` - `zM` - Fold all ``, `` - `i`: focus
/// ``, `` - `zo` / `zc` - ... ``, `` - `i` (any tab): focus ``.
fn list_line(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix("- ")?;
    if !rest.starts_with('`') {
        return None;
    }
    // The key: backtick spans joined by ` / `, ` | `, `, `.
    let mut key_end = 0;
    let mut i = 0;
    let s = rest;
    loop {
        let after = &s[i..];
        let n = after.chars().take_while(|&c| c == '`').count();
        if n == 0 {
            break;
        }
        let ticks = "`".repeat(n);
        let close = after[n..].find(&ticks)?;
        i += n + close + n;
        key_end = i;
        let tail = &s[i..];
        let sep = [" / ", " | ", ", "]
            .iter()
            .find(|p| tail.starts_with(**p) && tail[p.len()..].starts_with('`'));
        match sep {
            Some(p) => i += p.len(),
            None => break,
        }
    }
    let key = unticks(&s[..key_end]).trim().to_string();
    let tail = &s[key_end..];
    let what = if let Some(w) = [" - ", ": ", " -- ", " = "]
        .iter()
        .find_map(|p| tail.strip_prefix(*p))
    {
        w.trim().to_string()
    } else if tail.starts_with(" (") {
        tail.trim().to_string()
    } else {
        return None;
    };
    (!key.is_empty()).then_some((key, what))
}

/// A table row whose first cell is backticked: its key and the other
/// cells joined.
fn table_row(line: &str) -> Option<(String, String)> {
    let t = line.trim();
    if !t.starts_with("| `") {
        return None;
    }
    // Split at `|` outside backticks (a key may be `` `|` ``) and `\|`.
    let mut cells: Vec<String> = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = t[1..].chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '`' {
            // A whole span: a run of n backticks to the next run of n.
            let n = chars[i..].iter().take_while(|&&c| c == '`').count();
            let mut j = i + n;
            let mut end = None;
            while j < chars.len() {
                let m = chars[j..].iter().take_while(|&&c| c == '`').count();
                if m == n {
                    end = Some(j + m);
                    break;
                }
                j += m.max(1);
            }
            let stop = end.unwrap_or(i + n);
            cur.extend(&chars[i..stop]);
            i = stop;
            continue;
        }
        if c == '|' && (i == 0 || chars[i - 1] != '\\') {
            cells.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
        i += 1;
    }
    if !cur.trim().is_empty() {
        cells.push(cur);
    }
    let mut cells = cells.into_iter().map(|c| c.trim().replace("\\|", "|"));
    let key = unticks(&cells.next()?).trim().to_string();
    let what: Vec<String> = cells
        .filter(|c| !c.is_empty() && c != "-")
        .map(|c| c.to_string())
        .collect();
    (!key.is_empty()).then(|| (key, what.join(" - ")))
}

/// A `kludge ...` / `kl ...` line of a fenced block: the command and its
/// `# comment`.
fn command_line(line: &str) -> Option<(String, String)> {
    let t = line.trim().trim_start_matches("$ ");
    if !(t.starts_with("kludge ") || t.starts_with("kl ")) {
        return None;
    }
    let (cmd, comment) = match t.find(" #") {
        Some(i) => (&t[..i], t[i + 2..].trim()),
        None => (t, ""),
    };
    Some((cmd.trim().to_string(), comment.to_string()))
}

/// The display section of a reference section title: `Git tab - Preview
/// pane` -> `Preview pane`, `HTTP - sidebar` -> `sidebar`.
fn ref_section(tab: &str, title: &str) -> String {
    for p in [format!("{tab} tab - "), format!("{tab} - ")] {
        if let Some(rest) = title.strip_prefix(&p) {
            return rest.to_string();
        }
    }
    title.to_string()
}

/// The tab a guide heading path is about, nearest heading first: its
/// title and `[ui] tabs` key.
fn tab_of_headings(hpath: &[String]) -> Option<(&'static str, &'static str)> {
    for h in hpath.iter().rev() {
        for (key, title, _, _) in help_corpus::TAB_LINES {
            if h.starts_with(&format!("{title} tab")) {
                return Some((title, key));
            }
        }
        if h.starts_with("DB view") || h.starts_with("The DB view") {
            return Some(("Notes", "notes"));
        }
    }
    None
}

/// The tab a whole guide is about.
fn tab_of_guide(path: &str) -> Option<(&'static str, &'static str)> {
    Some(match path {
        "docs/guides/editor.md" => ("Editor", "editor"),
        "docs/guides/git.md" => ("Git", "git"),
        "docs/guides/http.md" => ("HTTP", "http"),
        "docs/guides/cloud.md" => ("Cloud", "cloud"),
        "docs/guides/notes.md" | "docs/guides/db.md" => ("Notes", "notes"),
        "docs/guides/settings.md" => ("Settings", "settings"),
        "docs/guides/files.md" => ("Files", "files"),
        _ => return None,
    })
}

/// `docs/guides/local-model.md` -> `Local-model`.
fn guide_label(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    let stem = name.strip_suffix(".md").unwrap_or(name);
    let mut c = stem.chars();
    match c.next() {
        Some(f) => f.to_ascii_uppercase().to_string() + c.as_str(),
        None => String::new(),
    }
}

/// The CLI areas whose `VERBS` the entries hold: `(area, what it is,
/// verbs)`.
pub(crate) fn cli_areas() -> Vec<(
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
)> {
    vec![
        ("kg", "the code index", crate::kg_cmd::VERBS),
        ("profile", "the profiles", crate::profile_cmd::VERBS),
        ("db", "the database", crate::db_cmd::VERBS),
        ("config", "the config documents", crate::config_cmd::VERBS),
        ("embeddings", "the embedder", crate::embeddings_cmd::VERBS),
        ("slm", "the local model", crate::slm_cmd::VERBS),
        ("keys", "the key search", crate::keys_cmd::VERBS),
        #[cfg(feature = "tab-http")]
        ("http", "the HTTP tab's requests", crate::http_cmd::VERBS),
        #[cfg(feature = "tab-notes")]
        ("notes", "the notes", crate::notes_cmd::VERBS),
        #[cfg(feature = "tab-cloud")]
        (
            "cloud",
            "the Cloud tab's services",
            crate::cloud_cmd::quick::VERBS,
        ),
    ]
}

/// One entry per CLI verb: the synopsis lines are the key (the first),
/// the rest the description.
fn cli_entries(out: &mut Vec<KeyEntry>) {
    for (area, about, verbs) in cli_areas() {
        for (_, usage) in verbs {
            let mut lines = usage.lines().map(str::trim).filter(|l| !l.is_empty());
            let Some(key) = lines.next() else { continue };
            let what: Vec<&str> = lines.filter(|l| !l.starts_with("kludge ")).collect();
            // `kludge db compact [table]` -> `kludge db compact`.
            out.push(KeyEntry {
                key: key.to_string(),
                what: what.join(" "),
                tab: "CLI".into(),
                tab_key: None,
                section: format!("kludge {area}"),
                source: format!("cli:kludge {area}"),
                context: format!("{}, {about}", command_words(key)),
                questions: Vec::new(),
            });
        }
    }
}

/// The key reference's entries (tabs `in_build` lacks dropped).
fn ref_entries(in_build: &dyn Fn(&str) -> bool, out: &mut Vec<KeyEntry>) {
    for sec in help_corpus::reference_sections(help_corpus::HELP_REFERENCE) {
        let tab = sec.top.strip_suffix(" tab").unwrap_or(&sec.top).to_string();
        let tab_key = help_corpus::tab_key_of_title(&tab);
        if tab_key.is_some_and(|k| !in_build(k)) {
            continue;
        }
        let label = if sec.top == help_corpus::GLOBAL_TOP {
            "Global".to_string()
        } else {
            tab.clone()
        };
        let section = ref_section(&tab, &sec.title);
        for line in &sec.lines {
            let Some((key, what)) = help_corpus::binding(line) else {
                continue;
            };
            out.push(KeyEntry {
                key: key.to_string(),
                what: what.to_string(),
                tab: label.clone(),
                tab_key,
                section: section.clone(),
                source: format!("ref:{} > {}", sec.top, sec.title),
                context: format!("{} > {}", sec.top, sec.title),
                questions: Vec::new(),
            });
        }
    }
}

/// One guide's entries.
fn guide_entries(path: &'static str, text: &str, missing: &[&str], out: &mut Vec<KeyEntry>) {
    let (title, sections) = help_corpus::markdown_sections(text);
    let title = if title.is_empty() {
        guide_label(path)
    } else {
        title
    };
    for (mut hpath, lines) in sections {
        if hpath.is_empty() {
            hpath.push(title.clone());
        }
        if help_corpus::names_missing_tab(&hpath, missing) {
            continue;
        }
        let last = hpath.last().cloned().unwrap_or_default();
        let (tab, tab_key) = match tab_of_headings(&hpath).or_else(|| tab_of_guide(path)) {
            Some((t, k)) => (t.to_string(), Some(k)),
            None => (guide_label(path), None),
        };
        let n = hpath.len();
        let context = hpath[n.saturating_sub(2)..].join(" > ");
        let source = format!("{path}#{last}");
        let mut fence = false;
        let mut i = 0;
        while i < lines.len() {
            let line = lines[i];
            let t = line.trim_start();
            i += 1;
            if t.starts_with("```") || t.starts_with("~~~") {
                fence = !fence;
                continue;
            }
            let found = if fence {
                // A command with its `# comment`: one without says nothing
                // the section heading does not.
                command_line(line).filter(|(_, w)| !w.is_empty())
            } else if let Some((k, mut w)) = list_line(line) {
                // Continuation lines: indented, until a blank or a new item.
                while i < lines.len() {
                    let next = lines[i];
                    if next.trim().is_empty() || !next.starts_with(' ') {
                        break;
                    }
                    let nt = next.trim();
                    if nt.starts_with("- ") || nt.starts_with('|') {
                        break;
                    }
                    w.push(' ');
                    w.push_str(nt);
                    i += 1;
                }
                Some((k, w))
            } else {
                table_row(line)
            };
            let Some((key, what)) = found else { continue };
            out.push(KeyEntry {
                key,
                what,
                tab: tab.clone(),
                tab_key,
                section: unticks(&last),
                source: source.clone(),
                context: unticks(&context),
                questions: Vec::new(),
            });
        }
    }
}

/// Every entry of a build that has what `in_build` says (tests ask for
/// the slim build's from the default one).
pub(crate) fn entries_in(in_build: &dyn Fn(&str) -> bool) -> Vec<KeyEntry> {
    let mut out = Vec::new();
    ref_entries(in_build, &mut out);
    let missing = help_corpus::tabs_not_in_build(in_build);
    for (path, text) in help_corpus::GUIDES {
        if help_corpus::guide_in_build(path, in_build) {
            guide_entries(path, text, &missing, &mut out);
        }
    }
    cli_entries(&mut out);
    attach_questions(&mut out);
    out
}

/// `docs/guides/x.md#Heading` / `ref:...` as an entry's source spells it.
fn normal_source(src: &str) -> String {
    let src = src.trim();
    if src.starts_with("ref:") {
        return src.to_string();
    }
    match src.split_once('#') {
        Some((p, h)) => format!("{}#{}", p.trim(), h.trim_start_matches('#').trim()),
        None => src.to_string(),
    }
}

/// The question index's phrasings onto the entries of their section.
fn attach_questions(entries: &mut [KeyEntry]) {
    let mut by_source: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, e) in entries.iter().enumerate() {
        by_source.entry(e.source.clone()).or_default().push(i);
    }
    for (src, q) in help_corpus::question_lines(true, true) {
        let Some(owners) = by_source.get(&normal_source(&src)) else {
            continue;
        };
        for &i in owners {
            if !entries[i].questions.contains(&q) {
                entries[i].questions.push(q.clone());
            }
        }
    }
}

// ------------------------------------------------------------ the index

/// The entries with their BM25 (built once per process: [`Self::shipped`]).
pub(crate) struct KeyIndex {
    pub entries: Vec<KeyEntry>,
    /// Each entry's vector id ([`KeyEntry::id`]).
    pub ids: Vec<String>,
    /// The question index's phrasings, each once: (vector id, text).
    pub questions: Vec<(String, String)>,
    /// Each entry's questions (indices into `questions`).
    entry_questions: Vec<Vec<usize>>,
    /// The hash of every entry text and [`KEYS_VERSION`]: the table is
    /// current while its recorded hash is this.
    pub sha: String,
    bm25: Bm25,
    qbm25: Bm25,
}

/// The ranking's tunables; the defaults are what every search runs.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct KeyParams {
    /// The vector side's weight in the fusion.
    pub vec_weight: f32,
    /// The questions' BM25 weight against the entry text's.
    pub question_weight: f32,
    /// The question index's vector side's weight (the lexical side gets
    /// what the two vector weights leave).
    pub qvec_weight: f32,
    /// How deep each list goes into the fusion.
    pub fuse_depth: usize,
}

impl Default for KeyParams {
    fn default() -> Self {
        Self {
            vec_weight: VEC_WEIGHT,
            question_weight: QUESTION_WEIGHT,
            qvec_weight: QVEC_WEIGHT,
            fuse_depth: FUSE_DEPTH,
        }
    }
}

/// One ranked entry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Hit {
    pub entry: usize,
    pub score: f32,
}

impl KeyIndex {
    /// An index over `entries`.
    pub(crate) fn new(entries: Vec<KeyEntry>) -> Self {
        let docs: Vec<String> = entries.iter().map(KeyEntry::lexical_text).collect();
        let qdocs: Vec<String> = entries.iter().map(|e| e.questions.join("\n")).collect();
        let ids: Vec<String> = entries.iter().map(KeyEntry::id).collect();
        let mut questions: Vec<(String, String)> = Vec::new();
        let mut seen: HashMap<String, usize> = HashMap::new();
        let entry_questions: Vec<Vec<usize>> = entries
            .iter()
            .map(|e| {
                e.questions
                    .iter()
                    .map(|q| {
                        *seen.entry(q.clone()).or_insert_with(|| {
                            questions.push((question_id(q), q.clone()));
                            questions.len() - 1
                        })
                    })
                    .collect()
            })
            .collect();
        let mut h = Sha256::new();
        h.update(KEYS_VERSION.as_bytes());
        for e in &entries {
            h.update(e.embed_text().as_bytes());
            h.update([0]);
        }
        for (_, q) in &questions {
            h.update(q.as_bytes());
            h.update([1]);
        }
        Self {
            bm25: Bm25::new(&docs),
            qbm25: Bm25::new(&qdocs),
            sha: format!("{:x}", h.finalize()),
            ids,
            questions,
            entry_questions,
            entries,
        }
    }

    /// This build's index (built on first use, kept for the process).
    pub(crate) fn shipped() -> Arc<KeyIndex> {
        static IX: OnceLock<Arc<KeyIndex>> = OnceLock::new();
        IX.get_or_init(|| Arc::new(KeyIndex::new(entries_in(&help_corpus::this_build))))
            .clone()
    }

    /// The distinct texts to embed, by id.
    pub(crate) fn texts(&self) -> Vec<(String, String)> {
        let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
        let mut out = Vec::new();
        for (e, id) in self.entries.iter().zip(&self.ids) {
            if seen.insert(id) {
                out.push((id.clone(), e.embed_text()));
            }
        }
        for (id, q) in &self.questions {
            if seen.insert(id) {
                out.push((id.clone(), q.clone()));
            }
        }
        out
    }

    /// Whether `query` is about kludge at all (a word beyond general
    /// programming vocabulary, or a key the entries have).
    pub(crate) fn is_about_kludge(&self, query: &str) -> bool {
        help_corpus::is_about_kludge(query, &|t| self.bm25.has_token(t))
    }

    /// Rank every entry for `query`: BM25 (plus the questions'), fused
    /// with `cos` (entry id -> cosine) when given; an exact key first;
    /// one entry per (key, description).
    pub(crate) fn rank(&self, query: &str, cos: Option<&HashMap<String, f32>>) -> Vec<Hit> {
        self.rank_with(query, cos, &KeyParams::default())
    }

    /// [`Self::rank`] by `p` (the measurement sweeps them).
    pub(crate) fn rank_with(
        &self,
        query: &str,
        cos: Option<&HashMap<String, f32>>,
        p: &KeyParams,
    ) -> Vec<Hit> {
        let terms = key_terms(query);
        let (text, _) = self.bm25.search_terms(&terms);
        let (qs, _) = self.qbm25.search_terms(&terms);
        let mut sum: HashMap<usize, f32> = text.into_iter().collect();
        for (i, s) in qs {
            *sum.entry(i).or_default() += p.question_weight * s;
        }
        let mut lex: Vec<(usize, f32)> = sum.into_iter().collect();
        sort_desc(&mut lex);
        let want = query.split_whitespace().collect::<Vec<_>>().join(" ");
        let exact: Vec<usize> = if want.is_empty() {
            Vec::new()
        } else {
            (0..self.entries.len())
                .filter(|&i| key_alternatives(&self.entries[i].key).contains(&want))
                .collect()
        };
        // A query none of whose words any entry (or its questions) has,
        // and that is no key, matches nothing - whatever vectors are
        // nearest to it.
        if lex.is_empty() && exact.is_empty() {
            return Vec::new();
        }
        let mut scored: Vec<(usize, f32)> = match cos.filter(|c| !c.is_empty()) {
            None => {
                let best = lex.first().map_or(1.0, |x| x.1).max(f32::EPSILON);
                lex.iter().map(|&(i, s)| (i, s / best)).collect()
            }
            Some(cos) => {
                let mut cv: Vec<(usize, f32)> = self
                    .ids
                    .iter()
                    .enumerate()
                    .filter_map(|(i, id)| cos.get(id).map(|c| (i, *c)))
                    .collect();
                sort_desc(&mut cv);
                let lex_best = lex.first().map_or(0.0, |x| x.1).max(f32::EPSILON);
                let depth = p.fuse_depth.min(cv.len());
                let top = cv.first().map_or(0.0, |x| x.1);
                let floor = cv.get(depth.saturating_sub(1)).map_or(0.0, |x| x.1);
                let span = (top - floor).max(f32::EPSILON);
                let lex_weight = (1.0 - p.vec_weight - p.qvec_weight).max(0.0);
                let mut fused: HashMap<usize, f32> = HashMap::new();
                for &(i, s) in lex.iter().take(p.fuse_depth) {
                    *fused.entry(i).or_default() += lex_weight * s / lex_best;
                }
                for &(i, c) in cv.iter().take(depth) {
                    *fused.entry(i).or_default() += p.vec_weight * (c - floor) / span;
                }
                // The question index: an entry scores its section's best
                // question's cosine, over the questions' own span.
                let mut qc: Vec<f32> = self
                    .questions
                    .iter()
                    .filter_map(|(id, _)| cos.get(id).copied())
                    .collect();
                if p.qvec_weight > 0.0 && !qc.is_empty() {
                    qc.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
                    let qtop = qc[0];
                    let qfloor = qc[p.fuse_depth.min(qc.len()) - 1];
                    let qspan = (qtop - qfloor).max(f32::EPSILON);
                    for (i, qs) in self.entry_questions.iter().enumerate() {
                        let best = qs
                            .iter()
                            .filter_map(|&k| cos.get(&self.questions[k].0))
                            .fold(f32::MIN, |a, &b| a.max(b));
                        if best > qfloor {
                            *fused.entry(i).or_default() += p.qvec_weight * (best - qfloor) / qspan;
                        }
                    }
                }
                let mut v: Vec<(usize, f32)> = fused.into_iter().collect();
                sort_desc(&mut v);
                v
            }
        };
        // An exact key goes first.
        if !exact.is_empty() {
            let top = scored.first().map_or(1.0, |x| x.1) + 1.0;
            let mut first: Vec<(usize, f32)> = exact
                .iter()
                .map(|&i| {
                    let s = scored.iter().find(|x| x.0 == i).map_or(0.0, |x| x.1);
                    (i, top + s)
                })
                .collect();
            sort_desc(&mut first);
            scored.retain(|x| !exact.contains(&x.0));
            first.extend(scored);
            scored = first;
        }
        // One entry per (key, what): the reference and a guide often say
        // the same thing.
        let mut seen: std::collections::HashSet<(String, String)> = Default::default();
        scored
            .into_iter()
            .filter(|&(i, _)| {
                let e = &self.entries[i];
                seen.insert((
                    e.key.split_whitespace().collect::<String>(),
                    e.what.split_whitespace().collect::<String>().to_lowercase(),
                ))
            })
            .map(|(entry, score)| Hit { entry, score })
            .collect()
    }
}

fn sort_desc(v: &mut [(usize, f32)]) {
    v.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.0.cmp(&b.0))
    });
}

/// The query's BM25 terms: `help_corpus`'s (own words, its synonyms at
/// half weight) and [`KEY_SYNONYMS`] at half weight.
fn key_terms(query: &str) -> Vec<(String, f32)> {
    let mut terms = help_corpus::query_terms(query);
    let own: Vec<String> = terms
        .iter()
        .filter(|(_, w)| *w >= 1.0)
        .map(|(t, _)| t.clone())
        .collect();
    for t in &own {
        for (w, alts) in KEY_SYNONYMS {
            if help_corpus::stem(w) != *t {
                continue;
            }
            for a in *alts {
                let a = help_corpus::stem(a);
                if !terms.iter().any(|(x, _)| *x == a) {
                    terms.push((a, 0.5));
                }
            }
        }
    }
    terms
}

// ------------------------------------------------------------ vectors

/// The embedder's `(backend, model)`; an unnamed one is `embedder
/// unnamed`.
fn embedder_name(emb: &dyn kludge_kg::Embedder) -> (String, String) {
    emb.name()
        .unwrap_or_else(|| ("embedder".into(), "unnamed".into()))
}

/// What the embedder reads for a query: BGE models get their query
/// instruction.
pub(crate) fn query_text(emb: &dyn kludge_kg::Embedder, query: &str) -> String {
    let (_, model) = embedder_name(emb);
    if model.to_ascii_lowercase().contains("bge") {
        format!("{BGE_QUERY_PREFIX}{query}")
    } else {
        query.to_string()
    }
}

/// Whether the table holds `ix`'s vectors from `emb`: its recorded model
/// and the corpus hash match. `Err` says why not.
pub(crate) fn table_current(
    kv: &dyn KvStore,
    emb: &dyn kludge_kg::Embedder,
    ix: &KeyIndex,
) -> Result<(), String> {
    let (backend, model) = embedder_name(emb);
    match kludge_storage::vec_meta::recorded(kv, KEYS_TABLE) {
        None => return Err("the help key vectors are not built yet".into()),
        Some(id) if id.backend != backend || id.model != model => {
            return Err(format!(
                "the help key vectors are {}'s, not {model}'s",
                id.model
            ));
        }
        Some(_) => {}
    }
    match kv.get(KEYS_META, META_KEY) {
        Ok(Some(v)) if v == ix.sha.as_bytes() => Ok(()),
        _ => Err("the help key vectors are for another build".into()),
    }
}

/// What a build of the table starts from: the rows it keeps (the same
/// model wrote them at the table's dimension - a build cut short included)
/// or none, and whether a table is there to drop first.
struct BuildStart {
    /// The kept rows' ids (empty when starting over).
    have: std::collections::HashSet<String>,
    /// The kept rows' dimension.
    dim: Option<usize>,
    /// A table (of another model or dimension, or with no record) to drop.
    drop_first: bool,
}

fn build_start(
    kv: &dyn KvStore,
    vec: &dyn VectorStore,
    emb: &dyn kludge_kg::Embedder,
) -> Result<BuildStart, String> {
    let (backend, model) = embedder_name(emb);
    let recorded = kludge_storage::vec_meta::recorded(kv, KEYS_TABLE);
    let stored_dim = vec.dim(KEYS_TABLE).ok().flatten();
    let same = recorded
        .as_ref()
        .is_some_and(|r| r.backend == backend && r.model == model && stored_dim == Some(r.dim));
    if !same {
        return Ok(BuildStart {
            have: Default::default(),
            dim: None,
            drop_first: stored_dim.is_some(),
        });
    }
    let have = vec
        .list(KEYS_TABLE, usize::MAX)
        .map_err(|e| format!("read {KEYS_TABLE}: {e}"))?
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    Ok(BuildStart {
        have,
        dim: stored_dim,
        drop_first: false,
    })
}

/// What a build would embed: `(left, total)` - the texts the table lacks
/// (all of them when it is another model's or has none) of all `ix`'s
/// texts. Reads only.
pub(crate) fn pending(
    kv: &dyn KvStore,
    vec: &dyn VectorStore,
    emb: &dyn kludge_kg::Embedder,
    ix: &KeyIndex,
) -> Result<(usize, usize), String> {
    let start = build_start(kv, vec, emb)?;
    let texts = ix.texts();
    let left = texts
        .iter()
        .filter(|(id, _)| !start.have.contains(id))
        .count();
    Ok((left, texts.len()))
}

/// Build (or bring up to date) the table for `ix` with `emb`: a table of
/// another model (or dimension) is dropped first; only texts it lacks are
/// embedded; rows no entry has are removed. The model is recorded with
/// the first vector, before any row is written, and every batch is
/// written as it fills (a failure writes the rows embedded so far), so a
/// build cut short resumes where it stopped; the corpus hash is recorded
/// last (what [`table_current`] checks). A failed embed is tried again
/// after each [`EMBED_RETRY`] pause. `progress(done, total)` after each
/// batch. Returns how many texts were embedded. Blocking: a worker's or
/// the CLI's.
pub(crate) fn build_table(
    kv: &dyn KvStore,
    vec: &dyn VectorStore,
    emb: &dyn kludge_kg::Embedder,
    ix: &KeyIndex,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<usize, String> {
    build_table_with(kv, vec, emb, ix, progress, &std::thread::sleep)
}

/// [`build_table`] with the retry pause injected (tests never sleep).
pub(crate) fn build_table_with(
    kv: &dyn KvStore,
    vec: &dyn VectorStore,
    emb: &dyn kludge_kg::Embedder,
    ix: &KeyIndex,
    progress: &mut dyn FnMut(usize, usize),
    sleep: &dyn Fn(Duration),
) -> Result<usize, String> {
    if let Some(why) = emb.unavailable_reason() {
        return Err(why);
    }
    let (backend, model) = embedder_name(emb);
    let texts = ix.texts();
    if texts.is_empty() {
        return Ok(0);
    }
    let start = build_start(kv, vec, emb)?;
    let _ = kv.delete(KEYS_META, META_KEY);
    if start.drop_first {
        kv.drop_table(KEYS_TABLE)
            .map_err(|e| format!("drop {KEYS_TABLE}: {e}"))?;
    }
    let have = start.have;
    let wanted: std::collections::HashSet<&str> = texts.iter().map(|(id, _)| id.as_str()).collect();
    let todo: Vec<&(String, String)> = texts.iter().filter(|(id, _)| !have.contains(id)).collect();
    let total = todo.len();
    let kept = texts.len() - total;
    let mut done = 0;
    let mut batch: Vec<VectorRow> = Vec::with_capacity(BATCH);
    let mut dim = start.dim;
    let mut recorded = dim.is_some();
    let write = |batch: &mut Vec<VectorRow>, done: &mut usize| -> Result<(), String> {
        if batch.is_empty() {
            return Ok(());
        }
        vec.upsert(KEYS_TABLE, batch)
            .map_err(|e| format!("write {KEYS_TABLE}: {e}"))?;
        *done += batch.len();
        batch.clear();
        Ok(())
    };
    for (id, text) in &todo {
        let embedding = match embed_retrying(emb, text, sleep) {
            Ok(v) => v,
            Err(e) => {
                // Keep what this run embedded: the next build resumes.
                let _ = write(&mut batch, &mut done);
                return Err(format!(
                    "{e} ({} of {} key texts embedded; the next build resumes)",
                    kept + done,
                    texts.len()
                ));
            }
        };
        match dim {
            Some(d) if d != embedding.len() => {
                return Err(format!(
                    "{model} gave {}-dim vectors, the table holds {d}-dim ones",
                    embedding.len()
                ));
            }
            _ => dim = Some(embedding.len()),
        }
        if !recorded {
            let identity = kludge_storage::VecIdentity::new(&backend, &model, embedding.len());
            kludge_storage::vec_meta::record(kv, KEYS_TABLE, &identity)?;
            recorded = true;
        }
        batch.push(VectorRow {
            id: id.clone(),
            embedding,
            payload: serde_json::json!({ "text": text }),
        });
        if batch.len() >= BATCH {
            write(&mut batch, &mut done)?;
            progress(done, total);
        }
    }
    if !batch.is_empty() {
        write(&mut batch, &mut done)?;
        progress(done, total);
    }
    let stale: Vec<String> = have
        .into_iter()
        .filter(|id| !wanted.contains(id.as_str()))
        .collect();
    if !stale.is_empty() {
        vec.delete(KEYS_TABLE, &stale)
            .map_err(|e| format!("clean {KEYS_TABLE}: {e}"))?;
    }
    let Some(dim) = dim else {
        return Err(format!("{KEYS_TABLE}: nothing to record"));
    };
    let identity = kludge_storage::VecIdentity::new(&backend, &model, dim);
    kludge_storage::vec_meta::record(kv, KEYS_TABLE, &identity)?;
    kv.put(KEYS_META, META_KEY, ix.sha.as_bytes())?;
    Ok(total)
}

/// `emb.embed(text)`, tried again after each [`EMBED_RETRY`] pause; the
/// last error when every try failed.
fn embed_retrying(
    emb: &dyn kludge_kg::Embedder,
    text: &str,
    sleep: &dyn Fn(Duration),
) -> Result<Vec<f32>, String> {
    let mut last = match emb.embed(text) {
        Ok(v) => return Ok(v),
        Err(e) => e,
    };
    for pause in EMBED_RETRY {
        sleep(pause);
        match emb.embed(text) {
            Ok(v) => return Ok(v),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// The cosine of `query` with every entry text near it (entry id ->
/// similarity), from the table.
pub(crate) fn cosines(
    vec: &dyn VectorStore,
    emb: &dyn kludge_kg::Embedder,
    query: &str,
) -> Result<HashMap<String, f32>, String> {
    let q = emb.embed(&query_text(emb, query))?;
    let hits = vec
        .search(KEYS_TABLE, &q, VEC_K)
        .map_err(|e| format!("search {KEYS_TABLE}: {e}"))?;
    Ok(hits.into_iter().map(|h| (h.id, 1.0 - h.distance)).collect())
}

/// A search's outcome: the hits, and why the vectors were left out
/// (`None`: they took part).
#[derive(Clone, Debug)]
pub(crate) struct Found {
    pub hits: Vec<Hit>,
    pub text_only: Option<String>,
}

/// `vectors unavailable: <reason>; text matches only` (the line `kludge
/// notes search` prints).
pub(crate) fn text_only_line(reason: &str) -> String {
    format!("vectors unavailable: {reason}; text matches only")
}

/// A help question's answer from `found`: the best [`CHAT_HITS`] entries
/// as lines, then a `sources:` line (ASCII). Nothing found: where to look.
pub(crate) fn chat_answer(ix: &KeyIndex, found: &Found) -> String {
    let hits: Vec<&KeyEntry> = found
        .hits
        .iter()
        .take(CHAT_HITS)
        .map(|h| &ix.entries[h.entry])
        .collect();
    if hits.is_empty() {
        return "No keybinding or command matches that. Try `?` (the searchable key help) or \
`kludge keys <words>`."
            .to_string();
    }
    let mut out: Vec<String> = hits.iter().map(|e| e.chat_line()).collect();
    let mut sources: Vec<String> = Vec::new();
    for e in &hits {
        let s = match e.source.strip_prefix("ref:") {
            Some(r) => format!("{r} (key reference)"),
            None => e.source.clone(),
        };
        if !sources.contains(&s) {
            sources.push(s);
        }
    }
    out.push(format!("sources: {}", sources.join(", ")));
    out.join("\n")
        .chars()
        .map(|c| {
            if c == '\n' || (c.is_ascii() && !c.is_ascii_control()) {
                c
            } else {
                '-'
            }
        })
        .collect()
}

// ------------------------------------------------------------ the slot

/// How long after a failed build the next search tries again.
const BUILD_RETRY: Duration = Duration::from_secs(300);

/// The server's key search: the table built on first use on a
/// `kludge-help-keys` thread, text-only searches meanwhile.
pub(crate) struct KeysSlot {
    kv: Arc<dyn KvStore>,
    vec: Mutex<Option<Arc<dyn VectorStore>>>,
    embedder: Arc<dyn kludge_kg::Embedder>,
    state: Mutex<SlotState>,
    builds: AtomicU32,
}

#[derive(Default)]
struct SlotState {
    building: bool,
    retry_after: Option<Instant>,
    /// The model the table was last found current for.
    current_for: Option<(String, String)>,
}

impl KeysSlot {
    /// A slot over `kv` embedding with `embedder`; no vector store until
    /// [`Self::set_vec`] (text-only until then).
    pub(crate) fn new(kv: Arc<dyn KvStore>, embedder: Arc<dyn kludge_kg::Embedder>) -> Arc<Self> {
        Arc::new(Self {
            kv,
            vec: Mutex::new(None),
            embedder,
            state: Mutex::new(SlotState::default()),
            builds: AtomicU32::new(0),
        })
    }

    /// The vector store the table lives in.
    pub(crate) fn set_vec(&self, vec: Arc<dyn VectorStore>) {
        *self.vec.lock().unwrap_or_else(|e| e.into_inner()) = Some(vec);
    }

    /// Table builds started so far (tests).
    #[cfg(test)]
    pub(crate) fn build_count(&self) -> u32 {
        self.builds.load(Ordering::Relaxed)
    }

    /// Whether a build runs (tests).
    #[cfg(test)]
    pub(crate) fn is_building(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .building
    }

    /// The vectors' state: `Ok(store)` when the table is current, else
    /// why not (a build started when one is due). No embedding here.
    fn ready(self: &Arc<Self>, ix: &Arc<KeyIndex>) -> Result<Arc<dyn VectorStore>, String> {
        let Some(vec) = self.vec.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
            return Err("no vector store".into());
        };
        if let Some(why) = self.embedder.unavailable_reason() {
            return Err(why);
        }
        let name = embedder_name(self.embedder.as_ref());
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.current_for.as_ref() == Some(&name) {
            return Ok(vec);
        }
        if st.building {
            return Err("the help key vectors are being built".into());
        }
        match table_current(self.kv.as_ref(), self.embedder.as_ref(), ix) {
            Ok(()) => {
                st.current_for = Some(name);
                return Ok(vec);
            }
            Err(why) => {
                let due = st.retry_after.is_none_or(|t| Instant::now() >= t);
                if !due {
                    return Err(why);
                }
                st.building = true;
                drop(st);
                self.spawn_build(vec, ix.clone());
                Err(format!("{why} (building them now)"))
            }
        }
    }

    fn spawn_build(self: &Arc<Self>, vec: Arc<dyn VectorStore>, ix: Arc<KeyIndex>) {
        self.builds.fetch_add(1, Ordering::Relaxed);
        let me = self.clone();
        let spawned = std::thread::Builder::new()
            .name("kludge-help-keys".into())
            .spawn(move || {
                let res = build_table(
                    me.kv.as_ref(),
                    vec.as_ref(),
                    me.embedder.as_ref(),
                    &ix,
                    &mut |_, _| {},
                );
                let mut st = me.state.lock().unwrap_or_else(|e| e.into_inner());
                st.building = false;
                match res {
                    Ok(_) => {
                        st.current_for = Some(embedder_name(me.embedder.as_ref()));
                        st.retry_after = None;
                    }
                    Err(e) => {
                        log(&format!("help keys: build failed, text only: {e}"));
                        st.retry_after = Some(Instant::now() + BUILD_RETRY);
                    }
                }
            });
        if let Err(e) = spawned {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.building = false;
            st.retry_after = Some(Instant::now() + BUILD_RETRY);
            log(&format!("help keys: thread: {e}"));
        }
    }

    /// Search for `query` (embeds it when the table is current: call on a
    /// worker, never under the chat lock).
    pub(crate) fn search(self: &Arc<Self>, query: &str) -> (Arc<KeyIndex>, Found) {
        let ix = KeyIndex::shipped();
        let cos = self
            .ready(&ix)
            .and_then(|vec| cosines(vec.as_ref(), self.embedder.as_ref(), query));
        let found = match cos {
            Ok(c) => Found {
                hits: ix.rank(query, Some(&c)),
                text_only: None,
            },
            Err(why) => Found {
                hits: ix.rank(query, None),
                text_only: Some(why),
            },
        };
        (ix, found)
    }
}

/// A line for the server log (stderr when it is not a terminal).
fn log(msg: &str) {
    use std::io::IsTerminal;
    if !std::io::stderr().is_terminal() && !cfg!(test) {
        eprintln!("{msg}");
    }
}

#[cfg(test)]
#[path = "help_keys_tests.rs"]
pub(crate) mod tests;
