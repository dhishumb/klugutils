//! The neighbourhood builder (K3, `docs/plans/kg-slice-3.md` section 1):
//! "top-k chunks near the question" replaced by a small graph
//! neighbourhood - the hybrid hits, the symbols they hold, one hop of
//! `uses` edges, the notes linking those symbols (`notes/code_links`),
//! the notes near the question and the hub of each repo touched - and
//! a packer that fills a token budget cheapest-first (decision notes,
//! signatures, hub layout, chunk bodies). The chat's RAG, `!agent`,
//! `!design` and `kludge kg neighbourhood` all retrieve through this one
//! path, so the CLI sees what the chat sees.
//!
//! Nothing here touches a tab crate or an agent: the notes are read
//! straight from `notes/items` (vector + `fts_notes`) and
//! `notes/code_links`.

use std::collections::BTreeMap;
use std::path::Path;

use kludge_storage::NOTES_TABLE;

use crate::code_links;
use crate::edges::{Edge, SymbolId, USES};
use crate::hub::RepoHub;
use crate::index::{Hit, Index, kind_label};
use crate::symbols::Symbol;

/// Estimated tokens in `s`: `chars / 3.5`, rounded up (a conservative
/// count for Copilot's tokenizer, which is not ours).
pub fn est_tokens(s: &str) -> usize {
    (s.chars().count() * 2).div_ceil(7)
}

/// How wide a neighbourhood to build.
#[derive(Clone, Debug)]
pub struct NeighbourhoodOpts {
    /// Hybrid code hits to start from.
    pub top_k: usize,
    /// `uses` edges kept per symbol, each way.
    pub uses_cap: usize,
    /// Notes near the query (vectors + full text).
    pub note_k: usize,
    /// Only this repo root (canonical, as the index stores it).
    pub repo: Option<String>,
}

impl Default for NeighbourhoodOpts {
    fn default() -> Self {
        Self {
            top_k: 8,
            uses_cap: 8,
            note_k: 6,
            repo: None,
        }
    }
}

/// A note line linking a symbol or a file (from `notes/code_links`).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct NoteRef {
    pub id: String,
    pub title: String,
    /// 1-based line in the note's body.
    pub line: u32,
    pub repo: String,
    pub path: String,
    /// Empty for a file link.
    pub symbol: String,
}

/// A note near the query (vector / full-text over `notes/items`).
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct NoteHit {
    pub id: String,
    pub title: String,
    /// The `## Decision` paragraph of a decision note, else the first
    /// lines of the body.
    pub snippet: String,
    pub score: f32,
    /// Tagged `decision`, or titled `Decision: ...`.
    pub decision: bool,
}

/// What the graph knows around a question.
#[derive(Clone, Debug, Default)]
pub struct Neighbourhood {
    pub query: String,
    /// Hybrid code hits, best first (the index's order, or the caller's
    /// after [`Neighbourhood::with_hits`]).
    pub hits: Vec<Hit>,
    /// The definitions those chunks hold (signature, lines), deduped.
    pub symbols: Vec<Symbol>,
    /// One hop of `uses`, out and in, from `symbols`.
    pub uses: Vec<Edge>,
    /// Notes linking `symbols` (then their files).
    pub linked: Vec<NoteRef>,
    /// Notes near the query, decisions marked.
    pub notes: Vec<NoteHit>,
    /// One per repo touched by `hits`.
    pub hubs: Vec<RepoHub>,
    /// The embed failed: `hits` and `notes` are full-text matches only,
    /// and this is why (`hybrid::vectors_unavailable_line` says it).
    pub vectors_unavailable: Option<String>,
}

/// What kind of section a packed piece is (the pack order).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SectionKind {
    Decision,
    Note,
    Signature,
    HubLayout,
    Chunk,
}

/// Where a packed section points in the code (the search modal's
/// `Enter` / `w`). Never serialized, so `--json` stays as it was.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Anchor {
    /// The canonical root.
    pub repo_root: String,
    /// Repo-relative; empty for a hub with neither a manifest nor an
    /// entry point.
    pub path: String,
    /// 1-based.
    pub line: usize,
    /// The qualname the section is about; empty for a file / window.
    pub symbol: String,
}

/// One packed piece: a header line and its body.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Section {
    pub kind: SectionKind,
    pub header: String,
    pub body: String,
    pub tokens: usize,
    /// A chunk's hit (its start line, the symbol it reports), the first
    /// definition of the signature section, a hub's first manifest /
    /// entry point; `None` for a note.
    #[serde(skip)]
    pub anchor: Option<Anchor>,
}

/// A neighbourhood cut to a budget.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Packed {
    pub sections: Vec<Section>,
    pub tokens: usize,
    /// Sections that did not fit.
    pub left_out: usize,
    /// Chunk sections sent per repo name (the egress line).
    pub per_repo: Vec<(String, usize)>,
}

impl Packed {
    /// The sections as one text: `header\nbody\n\n` each.
    pub fn text(&self) -> String {
        let mut out = String::new();
        for s in &self.sections {
            out.push_str(&s.header);
            out.push('\n');
            out.push_str(&s.body);
            if !s.body.ends_with('\n') {
                out.push('\n');
            }
            out.push('\n');
        }
        out
    }

    /// `5 snippets (api 3, web 2), 2 decision notes, 1 hub, ~3,400 tokens`.
    pub fn summary(&self) -> String {
        let chunks = self
            .sections
            .iter()
            .filter(|s| s.kind == SectionKind::Chunk)
            .count();
        let decisions = self
            .sections
            .iter()
            .filter(|s| s.kind == SectionKind::Decision)
            .count();
        let hubs = self
            .sections
            .iter()
            .filter(|s| s.kind == SectionKind::HubLayout)
            .count();
        let per: Vec<String> = self
            .per_repo
            .iter()
            .map(|(r, n)| format!("{r} {n}"))
            .collect();
        let mut s = format!("{chunks} snippet{}", if chunks == 1 { "" } else { "s" });
        if !per.is_empty() {
            s.push_str(&format!(" ({})", per.join(", ")));
        }
        s.push_str(&format!(
            ", {decisions} decision note{}, {hubs} hub{}, ~{} tokens",
            if decisions == 1 { "" } else { "s" },
            if hubs == 1 { "" } else { "s" },
            thousands(self.tokens)
        ));
        if self.left_out > 0 {
            s.push_str(&format!(", {} left out", self.left_out));
        }
        s
    }
}

fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Lines a chunk body is cut at in a pack.
pub const MAX_CHUNK_LINES: usize = 60;

impl Neighbourhood {
    /// The neighbourhood a model may see (`kludge ask`, the chat's RAG,
    /// the search modal's RAG / Ask): hits in a secret file
    /// ([`kludge_storage::is_secret_path`]) dropped with what only they
    /// brought ([`Neighbourhood::retain_hits`]), notes and links titled
    /// or pathed like one dropped, the hubs' layout lines and entry points
    /// naming one left out, and every text a pack reads through
    /// [`kludge_storage::mask_text`].
    pub fn for_a_model(self) -> Self {
        use kludge_storage::{is_secret_path, mask_text};
        let mut n = self.retain_hits(&|h: &Hit| !is_secret_path(&h.path), 0);
        let m = |s: &mut String| *s = mask_text(s).0;
        n.notes.retain(|x| !is_secret_path(&x.title));
        n.linked
            .retain(|l| !is_secret_path(&l.title) && !is_secret_path(&l.path));
        for h in &mut n.hits {
            m(&mut h.snippet);
        }
        for x in &mut n.notes {
            m(&mut x.snippet);
        }
        for s in &mut n.symbols {
            m(&mut s.signature);
            m(&mut s.doc);
        }
        for h in &mut n.hubs {
            h.layout
                .retain(|l| !is_secret_path(l.split_whitespace().next().unwrap_or(l)));
            h.entry_points.retain(|(p, _)| !is_secret_path(p));
        }
        n
    }

    /// The same neighbourhood with `hits` in the caller's order (the
    /// chat's recency blend); the pack follows it.
    pub fn with_hits(mut self, hits: Vec<Hit>) -> Self {
        self.hits = hits;
        self
    }

    /// The same neighbourhood with only the hits `keep` accepts, in
    /// order, at most `limit` (0 = all) - and without what only the
    /// dropped hits brought: their symbols (the ones a kept chunk holds
    /// whole or names stay), the `uses` edges touching no kept symbol,
    /// the links into dropped code and the hubs of repos no kept hit is
    /// in. The notes near the query stay (the question found them, not
    /// the code). [`Neighbourhood::with_hits`] re-derives nothing; this
    /// is the one to filter with.
    pub fn retain_hits(mut self, keep: &dyn Fn(&Hit) -> bool, limit: usize) -> Self {
        self.hits.retain(|h| keep(h));
        if limit > 0 {
            self.hits.truncate(limit);
        }
        let hits = &self.hits;
        self.symbols.retain(|s| {
            hits.iter().any(|h| {
                h.repo_root == s.repo
                    && h.path == s.path
                    && ((s.start >= h.start_line && s.end <= h.end_line)
                        || h.symbol.as_deref() == Some(s.qualname.as_str()))
            })
        });
        let ids: Vec<SymbolId> = self.symbols.iter().map(SymbolId::of).collect();
        self.uses
            .retain(|e| ids.contains(&e.src) || ids.contains(&e.dst));
        let symbols = &self.symbols;
        self.linked.retain(|l| {
            if l.symbol.is_empty() {
                hits.iter()
                    .any(|h| h.repo_name() == l.repo && h.path == l.path)
            } else {
                symbols.iter().any(|s| {
                    repo_name(&s.repo) == l.repo && s.path == l.path && s.qualname == l.symbol
                })
            }
        });
        self.hubs
            .retain(|hub| hits.iter().any(|h| h.repo_root == hub.root));
        self
    }

    /// `repo/path#qualname` per symbol (then `repo/path:start-end` per
    /// hit without one), `note: Title` per linked or decision note.
    pub fn provenance(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for s in &self.symbols {
            let p = format!("{}/{}#{}", repo_name(&s.repo), s.path, s.qualname);
            if !out.contains(&p) {
                out.push(p);
            }
        }
        for h in &self.hits {
            if h.symbol.as_deref().is_none_or(str::is_empty) {
                let p = format!("{}/{}", h.repo_name(), h.location());
                if !out.contains(&p) {
                    out.push(p);
                }
            }
        }
        for n in &self.linked {
            let p = format!("note: {}", n.title);
            if !out.contains(&p) {
                out.push(p);
            }
        }
        for n in self.notes.iter().filter(|n| n.decision) {
            let p = format!("note: {}", n.title);
            if !out.contains(&p) {
                out.push(p);
            }
        }
        out
    }

    /// The link targets (`repo:path#symbol`, without brackets) a decision
    /// note saved from this neighbourhood carries: one per symbol, then
    /// per file hit.
    pub fn links(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for s in &self.symbols {
            let l = code_links::link_text(repo_name(&s.repo), &s.path, &s.qualname);
            if !out.contains(&l) {
                out.push(l);
            }
        }
        for h in &self.hits {
            if h.symbol.as_deref().is_none_or(str::is_empty) {
                let l = code_links::link_text(h.repo_name(), &h.path, "");
                if !out.contains(&l) {
                    out.push(l);
                }
            }
        }
        out
    }

    /// Cheapest first, each section counted before it goes in, stop at
    /// the first that would pass `budget` (0 = no cap).
    pub fn pack(&self, budget: usize) -> Packed {
        let mut candidates: Vec<Section> = Vec::new();
        // (1) linked decision notes, (2) the other decision notes, then
        // the linked plain notes (a linked note not read: its link line)
        // and the other plain notes - each in `notes`' (ranked) order.
        let is_linked = |id: &str| self.linked.iter().any(|l| l.id == id);
        for n in self.notes.iter().filter(|n| n.decision && is_linked(&n.id)) {
            candidates.push(section(
                SectionKind::Decision,
                format!("--- note: {} (decision, linked) ---", n.title),
                n.snippet.clone(),
            ));
        }
        for n in self
            .notes
            .iter()
            .filter(|n| n.decision && !is_linked(&n.id))
        {
            candidates.push(section(
                SectionKind::Decision,
                format!("--- note: {} (decision) ---", n.title),
                n.snippet.clone(),
            ));
        }
        for n in self
            .notes
            .iter()
            .filter(|n| !n.decision && is_linked(&n.id))
        {
            candidates.push(section(
                SectionKind::Note,
                format!("--- note: {} (linked) ---", n.title),
                n.snippet.clone(),
            ));
        }
        let mut unread: Vec<&str> = Vec::new();
        for r in &self.linked {
            if self.notes.iter().any(|n| n.id == r.id) || unread.contains(&r.id.as_str()) {
                continue;
            }
            unread.push(&r.id);
            candidates.push(section(
                SectionKind::Note,
                format!("--- note: {} (linked) ---", r.title),
                format!(
                    "links {}",
                    code_links::link_text(&r.repo, &r.path, &r.symbol)
                ),
            ));
        }
        for n in self
            .notes
            .iter()
            .filter(|n| !n.decision && !is_linked(&n.id))
        {
            candidates.push(section(
                SectionKind::Note,
                format!("--- note: {} ---", n.title),
                n.snippet.clone(),
            ));
        }
        // (3) one signature line per symbol.
        if !self.symbols.is_empty() {
            let body: Vec<String> = self
                .symbols
                .iter()
                .map(|s| {
                    format!(
                        "{}  {}/{}:{}",
                        if s.signature.is_empty() {
                            kind_label(Some(s.kind.as_str()), &s.qualname)
                        } else {
                            s.signature.clone()
                        },
                        repo_name(&s.repo),
                        s.path,
                        s.start
                    )
                })
                .collect();
            let first = &self.symbols[0];
            candidates.push(anchored(
                section(
                    SectionKind::Signature,
                    "--- definitions ---".to_string(),
                    body.join("\n"),
                ),
                Anchor {
                    repo_root: first.repo.clone(),
                    path: first.path.clone(),
                    line: first.start as usize,
                    symbol: first.qualname.clone(),
                },
            ));
        }
        // (4) each touched hub's package + layout.
        for h in &self.hubs {
            let mut body = String::new();
            if let Some(p) = &h.package {
                body.push_str(&format!("package: {p}\n"));
            }
            if !h.entry_points.is_empty() {
                body.push_str("entry points: ");
                body.push_str(
                    &h.entry_points
                        .iter()
                        .map(|(p, what)| format!("{p}  {what}"))
                        .collect::<Vec<_>>()
                        .join("; "),
                );
                body.push('\n');
            }
            if !h.deps.is_empty() {
                body.push_str("depends on: ");
                body.push_str(
                    &h.deps
                        .iter()
                        .map(|d| d.name.clone())
                        .collect::<Vec<_>>()
                        .join(", "),
                );
                body.push('\n');
            }
            for l in &h.layout {
                body.push_str(l);
                body.push('\n');
            }
            let path = h
                .deps
                .iter()
                .map(|d| d.manifest.clone())
                .find(|m| !m.is_empty())
                .or_else(|| h.entry_points.first().map(|(p, _)| p.clone()))
                .unwrap_or_default();
            candidates.push(anchored(
                section(
                    SectionKind::HubLayout,
                    format!("--- repo: {} ---", h.name),
                    body,
                ),
                Anchor {
                    repo_root: h.root.clone(),
                    path,
                    line: 1,
                    symbol: String::new(),
                },
            ));
        }
        // (5) chunk bodies in rank order, cut at MAX_CHUNK_LINES.
        for h in &self.hits {
            let header = match h.symbol_label() {
                Some(l) => format!("--- {}/{}  {l} ---", h.repo_name(), h.location()),
                None => format!("--- {}/{} ---", h.repo_name(), h.location()),
            };
            candidates.push(anchored(
                section(SectionKind::Chunk, header, cut_lines(&h.snippet)),
                Anchor {
                    repo_root: h.repo_root.clone(),
                    path: h.path.clone(),
                    line: h.start_line as usize,
                    symbol: h.symbol.clone().unwrap_or_default(),
                },
            ));
        }

        let mut out = Packed::default();
        let mut per: BTreeMap<String, usize> = BTreeMap::new();
        let mut stopped = false;
        for (i, c) in candidates.iter().enumerate() {
            if budget > 0 && out.tokens + c.tokens > budget {
                stopped = true;
                out.left_out = candidates.len() - i;
                break;
            }
            out.tokens += c.tokens;
            if c.kind == SectionKind::Chunk {
                let repo = c
                    .header
                    .trim_start_matches("--- ")
                    .split('/')
                    .next()
                    .unwrap_or("")
                    .to_string();
                *per.entry(repo).or_default() += 1;
            }
            out.sections.push(c.clone());
        }
        if !stopped {
            out.left_out = 0;
        }
        out.per_repo = per.into_iter().collect();
        out
    }

    /// The neighbourhood as data (`kludge kg neighbourhood --json`).
    pub fn to_json(&self) -> serde_json::Value {
        let hits: Vec<serde_json::Value> = self
            .hits
            .iter()
            .map(|h| {
                serde_json::json!({
                    "repo": h.repo_name(),
                    "repo_root": h.repo_root,
                    "path": h.path,
                    "start_line": h.start_line,
                    "end_line": h.end_line,
                    "score": round4(h.score),
                    "fused": round4(h.fused),
                    "symbol_lines": h.symbol_lines,
                    "symbol": h.symbol,
                    "kind": h.kind,
                    "snippet": h.snippet,
                })
            })
            .collect();
        let symbols: Vec<serde_json::Value> = self
            .symbols
            .iter()
            .map(|s| {
                serde_json::json!({
                    "repo": repo_name(&s.repo),
                    "path": s.path,
                    "name": s.name,
                    "qualname": s.qualname,
                    "kind": s.kind.as_str(),
                    "start": s.start,
                    "end": s.end,
                    "signature": s.signature,
                })
            })
            .collect();
        let node = |id: &SymbolId| {
            serde_json::json!({
                "repo": repo_name(&id.repo),
                "path": id.path,
                "qualname": id.qualname,
            })
        };
        let uses: Vec<serde_json::Value> = self
            .uses
            .iter()
            .map(|e| {
                serde_json::json!({
                    "src": node(&e.src),
                    "kind": e.kind,
                    "dst": node(&e.dst),
                    "w": e.w,
                })
            })
            .collect();
        let hubs: Vec<serde_json::Value> = self
            .hubs
            .iter()
            .map(|h| {
                serde_json::json!({
                    "name": h.name,
                    "root": h.root,
                    "package": h.package,
                    "layout": h.layout,
                    "entry_points": h.entry_points,
                    "deps": h.deps.iter().map(|d| serde_json::json!({
                        "name": d.name, "version": d.version, "kind": d.kind, "manifest": d.manifest
                    })).collect::<Vec<_>>(),
                })
            })
            .collect();
        let notes: Vec<serde_json::Value> = self
            .notes
            .iter()
            .map(|n| {
                serde_json::json!({
                    "id": n.id,
                    "title": n.title,
                    "snippet": n.snippet,
                    "score": round4(n.score),
                    "decision": n.decision,
                })
            })
            .collect();
        serde_json::json!({
            "query": self.query,
            "hits": hits,
            "symbols": symbols,
            "uses": uses,
            "linked": self.linked,
            "notes": notes,
            "hubs": hubs,
            "provenance": self.provenance(),
        })
    }
}

/// A score for JSON: four decimals (an `f32` widened to `f64` prints 17
/// digits, which neither reads well nor parses back to the same value).
fn round4(x: f32) -> f64 {
    (f64::from(x) * 1e4).round() / 1e4
}

fn section(kind: SectionKind, header: String, body: String) -> Section {
    let tokens = est_tokens(&header) + est_tokens(&body) + 2;
    Section {
        kind,
        header,
        body,
        tokens,
        anchor: None,
    }
}

fn anchored(mut s: Section, a: Anchor) -> Section {
    s.anchor = Some(a);
    s
}

/// The first [`MAX_CHUNK_LINES`] lines, then `... (N more lines)`.
pub fn cut_lines(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= MAX_CHUNK_LINES {
        return text.to_string();
    }
    let mut out = lines[..MAX_CHUNK_LINES].join("\n");
    out.push_str(&format!(
        "\n... ({} more lines)",
        lines.len() - MAX_CHUNK_LINES
    ));
    out
}

/// The root's last path component.
pub(crate) fn repo_name(root: &str) -> &str {
    Path::new(root)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(root)
}

/// Added to a linked decision note's rank over an unlinked note hit.
pub const LINKED_DECISION_BONUS: f32 = 0.30;
/// Added to a hit (and its symbols) whose symbol has a `uses` edge to
/// another hit's symbol. Fused scores without a name boost top out near
/// `2 / 61` (0.033), so this is a nudge of a few ranks, never enough to
/// put an unrelated but connected chunk above the relevant one (B1's
/// smoke with 0.10 did exactly that).
pub const EDGE_BONUS: f32 = 0.01;
/// Characters of a decision note's `## Decision` section kept.
const DECISION_SNIPPET_CHARS: usize = 400;
/// Non-empty body lines a plain note's snippet keeps.
const NOTE_SNIPPET_LINES: usize = 3;

/// The fields of a `notes/items` payload the neighbourhood reads (the
/// Notes tab's `NotePayload`; this crate never depends on that one).
#[derive(serde::Deserialize)]
struct NoteRow {
    #[serde(default)]
    title: String,
    #[serde(default)]
    body_md: String,
    #[serde(default)]
    tags: Vec<String>,
}

/// Whether a note is a decision: tagged `decision`, or titled
/// `Decision: ...` (any case).
pub fn is_decision(title: &str, tags: &[String]) -> bool {
    tags.iter()
        .any(|t| t.trim().eq_ignore_ascii_case("decision"))
        || title.trim_start().to_lowercase().starts_with("decision:")
}

/// What a note hit shows: the `## Decision` section of a decision note
/// (its first 400 characters), else (or when that section is empty) the
/// body's first three non-empty lines that are not headings (headings
/// only when there is nothing else).
pub fn note_snippet(body: &str, decision: bool) -> String {
    if decision && let Some(sec) = decision_section(body) {
        let mut out: String = sec.chars().take(DECISION_SNIPPET_CHARS).collect();
        if sec.chars().count() > DECISION_SNIPPET_CHARS {
            out.push_str("...");
        }
        return out;
    }
    let lines: Vec<&str> = body
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
        .collect();
    // Text lines first: a fresh template is all headings.
    let text: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect();
    let pick = if text.is_empty() { lines } else { text };
    pick.into_iter()
        .take(NOTE_SNIPPET_LINES)
        .collect::<Vec<_>>()
        .join("\n")
}

/// The text under a `## Decision` heading, to the next heading of level
/// one or two; `None` when absent or empty.
fn decision_section(body: &str) -> Option<String> {
    let mut lines = body.lines();
    lines.find(|l| {
        let t = l.trim();
        t.strip_prefix("## ")
            .is_some_and(|h| h.trim().eq_ignore_ascii_case("decision"))
    })?;
    let text: Vec<&str> = lines
        .take_while(|l| !(l.starts_with("## ") || l.starts_with("# ")))
        .collect();
    let text = text.join("\n").trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn note_hit(id: &str, row: NoteRow, score: f32) -> NoteHit {
    let decision = is_decision(&row.title, &row.tags);
    NoteHit {
        id: id.to_string(),
        title: row.title,
        snippet: note_snippet(&row.body_md, decision),
        score,
        decision,
    }
}

/// The rank bonus of each hit: [`EDGE_BONUS`] when one of its symbols
/// has a `uses` edge (either way) to a symbol of another hit.
fn edge_bonus(hit_symbols: &[Vec<SymbolId>], uses: &[Edge]) -> Vec<f32> {
    hit_symbols
        .iter()
        .enumerate()
        .map(|(i, mine)| {
            let others = |id: &SymbolId| {
                hit_symbols
                    .iter()
                    .enumerate()
                    .any(|(j, theirs)| j != i && theirs.contains(id))
            };
            let linked = uses.iter().any(|e| {
                (mine.contains(&e.src) && others(&e.dst))
                    || (mine.contains(&e.dst) && others(&e.src))
            });
            if linked { EDGE_BONUS } else { 0.0 }
        })
        .collect()
}

impl Index {
    /// The graph neighbourhood of `query`: one embed (shared by the code
    /// and the notes searches), then the symbols the hits hold, one hop
    /// of `uses` both ways, the notes linking those symbols (then their
    /// files), the notes near the query and the hub of each repo touched;
    /// ranked (hits and symbols by fused score plus [`EDGE_BONUS`], notes
    /// by fused score plus [`LINKED_DECISION_BONUS`]). Blocks on the
    /// embed - workers only.
    pub fn neighbourhood(
        &self,
        query: &str,
        opts: &NeighbourhoodOpts,
    ) -> Result<Neighbourhood, String> {
        // A failed embed - or a failed vector search over the chunks
        // (another dimension, a table being re-embedded) - leaves the
        // full-text halves (code and notes); the error is the answer
        // only when they find nothing either.
        let (q, mut unavailable) = match self.embedder.embed(query) {
            Ok(q) => (Some(q), None),
            Err(e) => (None, Some(e)),
        };
        let root = opts.repo.clone();
        let accept = |h: &Hit| root.as_ref().is_none_or(|r| h.repo_root == *r);
        let hits = match &q {
            Some(q) => match self.search_where_vec(query, q, opts.top_k, opts.top_k * 4, &accept) {
                Ok(h) => h,
                Err(e) => {
                    unavailable = Some(crate::hybrid::store_reason(&e));
                    self.text_only(query, opts.top_k, opts.top_k * 4, &accept)
                }
            },
            None => self.text_only(query, opts.top_k, opts.top_k * 4, &accept),
        };
        let mut n = Neighbourhood {
            query: query.to_string(),
            vectors_unavailable: unavailable.clone(),
            ..Default::default()
        };
        // The definitions each chunk holds whole, or names; per hit, its
        // symbols' ids (for the edge bonus) and their first hit.
        let mut hit_symbols: Vec<Vec<SymbolId>> = Vec::with_capacity(hits.len());
        let mut sym_hit: Vec<usize> = Vec::new();
        for (i, h) in hits.iter().enumerate() {
            let mut mine = Vec::new();
            for s in self.symbols_in(&h.repo_root, &h.path) {
                let inside = s.start >= h.start_line && s.end <= h.end_line;
                let named = h.symbol.as_deref() == Some(s.qualname.as_str());
                if !(inside || named) {
                    continue;
                }
                mine.push(SymbolId::of(&s));
                if !n
                    .symbols
                    .iter()
                    .any(|x| x.path == s.path && x.qualname == s.qualname && x.repo == s.repo)
                {
                    n.symbols.push(s);
                    sym_hit.push(i);
                }
            }
            hit_symbols.push(mine);
        }
        // One hop of `uses`, out and in, `uses_cap` each way per symbol.
        for s in &n.symbols {
            let id = SymbolId::of(s);
            let out = self.edges_out(&id, USES).into_iter().take(opts.uses_cap);
            let inn = self.edges_in(&id, USES).into_iter().take(opts.uses_cap);
            for e in out.chain(inn) {
                if !n
                    .uses
                    .iter()
                    .any(|x| x.src == e.src && x.dst == e.dst && x.kind == e.kind)
                {
                    n.uses.push(e);
                }
            }
        }
        // Rank: fused + the edge bonus; stable, so ties keep the index's
        // order.
        let bonus = edge_bonus(&hit_symbols, &n.uses);
        let hit_rank: Vec<f32> = hits.iter().zip(&bonus).map(|(h, b)| h.fused + b).collect();
        let mut order: Vec<usize> = (0..hits.len()).collect();
        order.sort_by(|a, b| {
            hit_rank[*b]
                .partial_cmp(&hit_rank[*a])
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let pos: Vec<usize> = {
            let mut p = vec![0; hits.len()];
            for (rank, i) in order.iter().enumerate() {
                p[*i] = rank;
            }
            p
        };
        let mut syms: Vec<(usize, Symbol)> = std::mem::take(&mut n.symbols)
            .into_iter()
            .zip(sym_hit)
            .map(|(s, i)| (pos[i], s))
            .collect();
        syms.sort_by_key(|(p, _)| *p);
        n.symbols = syms.into_iter().map(|(_, s)| s).collect();
        let mut slots: Vec<Option<Hit>> = hits.into_iter().map(Some).collect();
        let hits: Vec<Hit> = order.iter().filter_map(|i| slots[*i].take()).collect();

        // Notes linking those symbols, then the hits' files.
        let rows = self.code_link_rows();
        if !rows.is_empty() {
            for s in &n.symbols {
                let repo = repo_name(&s.repo);
                for r in code_links::lookup(&rows, repo, &s.path, Some((&s.name, &s.qualname))) {
                    push_ref(&mut n.linked, r, repo, &s.path, &s.qualname);
                }
            }
            for h in &hits {
                for r in code_links::lookup(&rows, h.repo_name(), &h.path, None) {
                    push_ref(&mut n.linked, r, h.repo_name(), &h.path, "");
                }
            }
        }
        n.notes = self.notes_near(query, q.as_deref(), opts.note_k, &n.linked);
        // One hub per repo touched.
        let mut roots: Vec<&str> = Vec::new();
        for h in &hits {
            if !roots.contains(&h.repo_root.as_str()) {
                roots.push(&h.repo_root);
            }
        }
        for r in roots {
            if let Some(h) = self.hub(Path::new(r)) {
                n.hubs.push(h);
            }
        }
        n.hits = hits;
        if let Some(e) = unavailable
            && n.hits.is_empty()
            && n.notes.is_empty()
        {
            return Err(e);
        }
        Ok(n)
    }

    /// The notes near the query: the vector search over `notes/items`
    /// (with `q`, the query's vector) fused with `fts_notes` the hybrid
    /// way, `note_k` of them; then every note in `linked` not among
    /// them (read by id); ranked by fused score, a linked decision
    /// [`LINKED_DECISION_BONUS`] up. A store without notes (or with
    /// notes embedded at another dimension) gives none, never an error.
    fn notes_near(
        &self,
        query: &str,
        q: Option<&[f32]>,
        note_k: usize,
        linked: &[NoteRef],
    ) -> Vec<NoteHit> {
        let mut found: Vec<NoteHit> = Vec::new();
        if note_k > 0 {
            let pool = (note_k * 4).max(16);
            let vec: Vec<(String, NoteRow)> = q
                .and_then(|q| self.vec.search(NOTES_TABLE, q, pool).ok())
                .unwrap_or_default()
                .into_iter()
                .filter_map(|h| Some((h.id, serde_json::from_value::<NoteRow>(h.payload).ok()?)))
                .collect();
            let terms = crate::hybrid::text_terms(query);
            let text: Vec<(String, NoteRow)> = match self.text() {
                Some(ts) if !terms.is_empty() => ts
                    .search_any(NOTES_TABLE, &terms, pool)
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|t| {
                        let row = self.note_row(&t.id)?;
                        Some((t.id, row))
                    })
                    .collect(),
                _ => Vec::new(),
            };
            let mut fused = crate::hybrid::rrf(vec![(vec, true), (text, true)], |_, _| {});
            fused.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
            fused.truncate(note_k);
            found = fused
                .into_iter()
                .map(|(id, row, score)| note_hit(&id, row, score))
                .collect();
        }
        for l in linked {
            if found.iter().any(|f| f.id == l.id) {
                continue;
            }
            if let Some(row) = self.note_row(&l.id) {
                found.push(note_hit(&l.id, row, 0.0));
            }
        }
        for f in &mut found {
            if f.decision && linked.iter().any(|l| l.id == f.id) {
                f.score += LINKED_DECISION_BONUS;
            }
        }
        found.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        found
    }

    /// A note's payload by id (the KV side of the vector table).
    fn note_row(&self, id: &str) -> Option<NoteRow> {
        let v = self.kv.get(NOTES_TABLE, id.as_bytes()).ok().flatten()?;
        serde_json::from_slice(&v).ok()
    }
}

fn push_ref(out: &mut Vec<NoteRef>, r: code_links::LinkRef, repo: &str, path: &str, symbol: &str) {
    if out.iter().any(|o| o.id == r.id && o.line == r.line) {
        return;
    }
    out.push(NoteRef {
        id: r.id,
        title: r.title,
        line: r.line,
        repo: repo.to_string(),
        path: path.to_string(),
        symbol: symbol.to_string(),
    });
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn hit(repo: &str, path: &str, sym: Option<&str>, snippet: &str) -> Hit {
        Hit {
            repo_root: format!("/r/{repo}"),
            path: path.into(),
            start_line: 1,
            end_line: 1 + snippet.lines().count() as u32,
            score: 0.5,
            snippet: snippet.into(),
            symbol: sym.map(str::to_string),
            kind: sym.map(|_| "function".to_string()),
            fused: 0.5,
            symbol_lines: None,
        }
    }

    /// What a model may see: a hit in a secret file and a note titled
    /// like one dropped, every other text masked.
    #[test]
    fn for_a_model_drops_secret_files_and_masks_the_rest() {
        let n = Neighbourhood {
            hits: vec![
                hit("api", "config/.env", None, "DB=x"),
                hit(
                    "api",
                    "auth.py",
                    Some("login"),
                    "API_SECRET = \"sk-fake-123\"\nok()",
                ),
            ],
            notes: vec![
                NoteHit {
                    id: "1".into(),
                    title: "Passwords".into(),
                    snippet: "root: hunter2".into(),
                    score: 0.4,
                    decision: false,
                },
                NoteHit {
                    id: "2".into(),
                    title: "Onboarding".into(),
                    snippet: "token = tok-fake-9".into(),
                    score: 0.3,
                    decision: false,
                },
            ],
            ..Default::default()
        }
        .for_a_model();
        assert_eq!(n.hits.len(), 1);
        assert_eq!(n.hits[0].path, "auth.py");
        assert!(
            !n.hits[0].snippet.contains("sk-fake"),
            "{}",
            n.hits[0].snippet
        );
        assert_eq!(n.notes.len(), 1);
        assert_eq!(n.notes[0].snippet, "token = ********");
        let text = n.pack(0).text();
        assert!(
            !text.contains("sk-fake") && !text.contains("hunter2"),
            "{text}"
        );
    }

    #[test]
    fn est_tokens_is_chars_over_three_and_a_half_rounded_up() {
        assert_eq!(est_tokens(""), 0);
        assert_eq!(est_tokens("abc"), 1);
        assert_eq!(est_tokens(&"x".repeat(7)), 2);
        assert_eq!(est_tokens(&"x".repeat(35)), 10);
    }

    #[test]
    fn pack_is_cheapest_first_and_stops_at_the_budget() {
        let n = Neighbourhood {
            query: "retry".into(),
            hits: vec![
                hit(
                    "api",
                    "app/main.py",
                    Some("handler"),
                    "def handler():\n    return 1\n",
                ),
                hit("web", "web/http.py", None, &"x = 1\n".repeat(80)),
            ],
            notes: vec![NoteHit {
                id: "n1".into(),
                title: "Decision: retries".into(),
                snippet: "Retry GETs three times.".into(),
                score: 0.9,
                decision: true,
            }],
            linked: vec![NoteRef {
                id: "n1".into(),
                title: "Decision: retries".into(),
                line: 10,
                repo: "web".into(),
                path: "web/http.py".into(),
                symbol: "Client.get".into(),
            }],
            ..Default::default()
        };
        let all = n.pack(0);
        let kinds: Vec<SectionKind> = all.sections.iter().map(|s| s.kind).collect();
        assert_eq!(
            kinds,
            [
                SectionKind::Decision,
                SectionKind::Chunk,
                SectionKind::Chunk
            ]
        );
        assert!(all.sections[0].header.contains("(decision, linked)"));
        assert!(all.sections[2].body.ends_with("... (20 more lines)"));
        assert_eq!(
            all.per_repo,
            [("api".to_string(), 1), ("web".to_string(), 1)]
        );
        assert_eq!(all.left_out, 0);
        assert!(
            all.summary()
                .starts_with("2 snippets (api 1, web 1), 1 decision note, 0 hubs, ~")
        );

        let small = n.pack(all.sections[0].tokens + all.sections[1].tokens);
        assert_eq!(small.sections.len(), 2);
        assert_eq!(small.left_out, 1);
        assert!(small.summary().ends_with(", 1 left out"));
        assert!(
            n.provenance()
                .contains(&"note: Decision: retries".to_string())
        );
        assert_eq!(n.links(), ["web:web/http.py"]);
        let j = n.to_json();
        assert_eq!(j["hits"].as_array().unwrap().len(), 2);
        assert_eq!(j["linked"][0]["symbol"], "Client.get");
    }

    // -- over a fixture store --------------------------------------------

    use std::sync::Arc;

    use kludge_storage::{KvStore, VectorRow, VectorStore};

    use crate::index::canonical_root;
    use crate::index::test_support::{index, repo};

    const USERS_PY: &str = "class UserRepo:\n    \"\"\"Rows of users.\"\"\"\n\n    def find(self, uid):\n        row = load_row(uid)\n        return row\n\n    def save(self, row):\n        return row\n";
    const DB_PY: &str = "def load_row(uid):\n    return {'id': uid}\n";
    const HTTP_PY: &str = "class Client:\n    def get(self, url):\n        for attempt in range(3):\n            return fetch(url)\n";

    const LINKED_TITLE: &str = "Decision: find reads through load_row";

    /// A note row the way the Notes tab writes one (`NoteStore::upsert`:
    /// the payload JSON, embedded `title\nbody`; the store feeds
    /// `fts_notes` itself).
    fn put_note(
        ix: &Index,
        db: &kludge_storage::SqliteStore,
        id: &str,
        title: &str,
        body: &str,
        tags: &[&str],
    ) {
        let embedding = ix.embedder().embed(&format!("{title}\n{body}")).unwrap();
        let payload = serde_json::json!({
            "title": title,
            "body_md": body,
            "tags": tags,
            "pinned": false,
            "attachments": [],
            "category": "decisions",
            "created_at": 1,
            "updated_at": 1,
        });
        VectorStore::upsert(
            db,
            NOTES_TABLE,
            &[VectorRow {
                id: id.into(),
                embedding,
                payload,
            }],
        )
        .unwrap();
    }

    /// Two repos (`api` with `UserRepo.find -> load_row`, `web` with
    /// `Client.get`) and three notes: a decision linked to `find`, an
    /// unlinked decision, a plain note. `(index, store, api, web)`.
    pub(crate) fn fixture() -> (
        Index,
        Arc<kludge_storage::SqliteStore>,
        std::path::PathBuf,
        std::path::PathBuf,
    ) {
        let (ix, db) = index();
        let api = repo(
            "nb-api",
            &[
                ("app/users.py", USERS_PY),
                ("app/db.py", DB_PY),
                ("pyproject.toml", "[project]\nname = \"api\"\n"),
            ],
        );
        let web = repo("nb-web", &[("web/http.py", HTTP_PY)]);
        ix.index_repo(&api).unwrap();
        ix.index_repo(&web).unwrap();
        let (api, web) = (canonical_root(&api), canonical_root(&web));
        put_note(
            &ix,
            &db,
            "n1",
            LINKED_TITLE,
            "## Context\nThe user cache.\n\n## Decision\nfind always goes through load_row so the cache stays in one place.\n\n## Links\n[[api:app/users.py#UserRepo.find]]\n",
            &["decision"],
        );
        put_note(
            &ix,
            &db,
            "n2",
            "Decision: client retries",
            "## Decision\nRetry a failed GET three times.\n",
            &[],
        );
        put_note(
            &ix,
            &db,
            "n3",
            "Onboarding checklist",
            "Read the users module.\n\nAsk about find.\nThird line.\nFourth line.\n",
            &["howto"],
        );
        let api_name = api.file_name().unwrap().to_str().unwrap().to_string();
        KvStore::put_many(
            db.as_ref(),
            code_links::TABLE,
            &[
                (
                    code_links::key(&api_name, "app/users.py", "UserRepo.find"),
                    code_links::encode_refs(&[code_links::LinkRef {
                        id: "n1".into(),
                        title: LINKED_TITLE.into(),
                        line: 8,
                    }]),
                ),
                (code_links::GEN_KEY.to_vec(), b"1".to_vec()),
            ],
        )
        .unwrap();
        (ix, db, api, web)
    }

    /// Section 1's test: the method's symbol and its `uses` edge, the
    /// linked decision note first in `pack(2000)`, the hubs of both
    /// repos; `pack(300)` leaves the chunks out and says so; `per_repo`;
    /// `provenance`; `to_json` round-trips.
    #[test]
    fn the_neighbourhood_of_a_question_over_two_repos_and_three_notes() {
        let (ix, _db, api, web) = fixture();
        let name = |p: &std::path::Path| p.file_name().unwrap().to_str().unwrap().to_string();
        let n = ix
            .neighbourhood(
                "UserRepo.find load the user row, retry the client get",
                &NeighbourhoodOpts::default(),
            )
            .unwrap();
        assert!(
            n.symbols.iter().any(|s| s.qualname == "UserRepo.find"),
            "{:?}",
            n.symbols
        );
        assert!(
            n.uses.iter().any(|e| e.src.qualname == "UserRepo.find"
                && e.dst.qualname == "load_row"
                && e.kind == USES),
            "{:?}",
            n.uses
        );
        // The hits: the class chunk first (named), reporting the method.
        assert_eq!(n.hits[0].symbol.as_deref(), Some("UserRepo.find"));
        // Notes: the linked decision first (its bonus), all three found,
        // decisions marked, snippets cut.
        let ids: Vec<&str> = n.notes.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(ids[0], "n1", "{:?}", n.notes);
        assert!(ids.contains(&"n2") && ids.contains(&"n3"), "{ids:?}");
        let by = |id: &str| n.notes.iter().find(|x| x.id == id).unwrap();
        assert!(by("n1").decision && by("n2").decision && !by("n3").decision);
        assert_eq!(
            by("n1").snippet,
            "find always goes through load_row so the cache stays in one place."
        );
        assert_eq!(
            by("n3").snippet,
            "Read the users module.\nAsk about find.\nThird line."
        );
        assert_eq!(n.linked.len(), 1);
        assert_eq!(n.linked[0].symbol, "UserRepo.find");
        let mut hubs: Vec<String> = n.hubs.iter().map(|h| h.name.clone()).collect();
        hubs.sort();
        let mut want = vec![name(&api), name(&web)];
        want.sort();
        assert_eq!(hubs, want);

        let all = n.pack(2000);
        assert_eq!(
            all.sections[0].header,
            format!("--- note: {LINKED_TITLE} (decision, linked) ---")
        );
        assert_eq!(all.sections[0].kind, SectionKind::Decision);
        assert_eq!(
            all.sections[1].header,
            "--- note: Decision: client retries (decision) ---"
        );
        let kinds: Vec<SectionKind> = all.sections.iter().map(|s| s.kind).collect();
        let mut sorted = kinds.clone();
        sorted.sort();
        assert_eq!(kinds, sorted, "cheapest first: {kinds:?}");
        assert!(kinds.contains(&SectionKind::Chunk) && kinds.contains(&SectionKind::HubLayout));
        assert!(all.tokens <= 2000 && all.left_out == 0, "{}", all.summary());
        let per: Vec<&str> = all.per_repo.iter().map(|(r, _)| r.as_str()).collect();
        assert!(
            per.contains(&name(&api).as_str()) && per.contains(&name(&web).as_str()),
            "{per:?}"
        );
        assert!(all.text().contains("def find(self, uid)"), "{}", all.text());

        let small = n.pack(300);
        assert!(small.tokens <= 300);
        assert!(
            small.sections.iter().all(|s| s.kind != SectionKind::Chunk),
            "{:?}",
            small.sections
        );
        assert!(small.per_repo.is_empty());
        assert!(small.left_out > 0);
        assert!(small.summary().contains("left out"), "{}", small.summary());
        assert_eq!(small.sections[0].header, all.sections[0].header);

        let prov = n.provenance();
        assert!(
            prov.contains(&format!("{}/app/users.py#UserRepo.find", name(&api))),
            "{prov:?}"
        );
        assert!(prov.contains(&format!("note: {LINKED_TITLE}")), "{prov:?}");
        assert!(
            n.links()
                .contains(&format!("{}:app/users.py#UserRepo.find", name(&api)))
        );

        let j = n.to_json();
        let back: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&j).unwrap()).unwrap();
        assert_eq!(back, j);
        assert_eq!(j["notes"][0]["id"], "n1");
        assert_eq!(j["notes"][0]["decision"], true);
        assert!(
            j["uses"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["src"]["qualname"] == "UserRepo.find")
        );
        assert_eq!(j["hubs"].as_array().unwrap().len(), 2);

        // `repo`: only that root's hits and hub.
        let only = ix
            .neighbourhood(
                "retry the client get",
                &NeighbourhoodOpts {
                    repo: Some(web.display().to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(!only.hits.is_empty());
        assert!(
            only.hits
                .iter()
                .all(|h| h.repo_root == web.display().to_string())
        );
        assert_eq!(only.hubs.len(), 1);
        let _ = (std::fs::remove_dir_all(api), std::fs::remove_dir_all(web));
    }

    /// The anchors `pack` fills (a chunk's hit, the first definition, a
    /// hub's manifest), none on a note, and none in the JSON;
    /// `retain_hits` drops what only the dropped hits brought.
    #[test]
    fn sections_carry_anchors_and_retain_hits_prunes_the_rest() {
        let (ix, _db, api, web) = fixture();
        let n = ix
            .neighbourhood(
                "UserRepo.find load the user row, retry the client get",
                &NeighbourhoodOpts::default(),
            )
            .unwrap();
        let all = n.pack(0);
        for s in &all.sections {
            match s.kind {
                SectionKind::Decision | SectionKind::Note => assert!(s.anchor.is_none()),
                _ => assert!(s.anchor.is_some(), "{s:?}"),
            }
        }
        let chunk = all
            .sections
            .iter()
            .find(|s| s.kind == SectionKind::Chunk)
            .unwrap();
        let a = chunk.anchor.as_ref().unwrap();
        assert_eq!(a.repo_root, n.hits[0].repo_root);
        assert_eq!(a.path, n.hits[0].path);
        assert_eq!(a.line, n.hits[0].start_line as usize);
        assert_eq!(a.symbol, "UserRepo.find");
        let sig = all
            .sections
            .iter()
            .find(|s| s.kind == SectionKind::Signature)
            .unwrap();
        let a = sig.anchor.as_ref().unwrap();
        assert_eq!(
            (a.path.as_str(), a.line, a.symbol.as_str()),
            (
                n.symbols[0].path.as_str(),
                n.symbols[0].start as usize,
                n.symbols[0].qualname.as_str()
            )
        );
        // The JSON shape: kind / header / body / tokens, no anchor.
        let j = serde_json::to_value(&all).unwrap();
        for s in j["sections"].as_array().unwrap() {
            let mut keys: Vec<&str> = s.as_object().unwrap().keys().map(|k| k.as_str()).collect();
            keys.sort();
            assert_eq!(keys, ["body", "header", "kind", "tokens"]);
        }

        // Only `web`'s hits: `api`'s symbols, edges, link and hub go.
        let web_root = web.display().to_string();
        let only = n.clone().retain_hits(&|h: &Hit| h.repo_root == web_root, 0);
        assert!(!only.hits.is_empty());
        assert!(only.hits.iter().all(|h| h.repo_root == web_root));
        assert!(
            only.symbols.iter().all(|s| s.repo == web_root),
            "{:?}",
            only.symbols
        );
        assert!(!only.symbols.iter().any(|s| s.qualname == "UserRepo.find"));
        assert!(
            only.uses
                .iter()
                .all(|e| e.src.repo == web_root || e.dst.repo == web_root)
        );
        assert!(only.linked.is_empty(), "{:?}", only.linked);
        assert_eq!(only.hubs.len(), 1);
        assert_eq!(only.hubs[0].root, web_root);
        assert_eq!(only.notes.len(), n.notes.len(), "the notes stay");
        // The limit cuts in order.
        let one = n.clone().retain_hits(&|_| true, 1);
        assert_eq!(one.hits.len(), 1);
        assert_eq!(
            (&one.hits[0].path, one.hits[0].start_line),
            (&n.hits[0].path, n.hits[0].start_line)
        );
        let _ = (std::fs::remove_dir_all(api), std::fs::remove_dir_all(web));
    }

    #[test]
    fn decisions_and_snippets() {
        assert!(is_decision("Decision: x", &[]));
        assert!(is_decision("decision: x", &[]));
        assert!(is_decision("Cache", &["Decision".into()]));
        assert!(!is_decision("Decisions made", &["howto".into()]));
        let long = format!("## Decision\n{}\n## Links\nx", "y".repeat(500));
        let s = note_snippet(&long, true);
        assert_eq!(s.chars().count(), 403);
        assert!(s.ends_with("..."));
        // A decision without the section: the first lines.
        assert_eq!(note_snippet("a\n\nb\nc\nd", true), "a\nb\nc");
        assert_eq!(
            note_snippet("## Decision\n\n## Links\n", true),
            "## Decision\n## Links"
        );
        // A filled-in template's text, not its headings.
        assert_eq!(
            note_snippet("## Context\n## Decision\n\n## Links\n- [[a:b#c]]\n", true),
            "- [[a:b#c]]"
        );
    }

    /// The edge bonus: a hit whose symbol uses another hit's symbol.
    #[test]
    fn the_edge_bonus_needs_an_edge_to_another_hit() {
        let id = |q: &str| SymbolId {
            repo: "/r".into(),
            path: "a.py".into(),
            qualname: q.into(),
        };
        let edge = Edge {
            src: id("a"),
            kind: USES.into(),
            dst: id("b"),
            w: 1,
        };
        let hit_syms = vec![vec![id("a")], vec![id("b")], vec![id("c")]];
        assert_eq!(
            edge_bonus(&hit_syms, &[edge.clone()]),
            [EDGE_BONUS, EDGE_BONUS, 0.0]
        );
        // Both ends in one hit: no bonus.
        assert_eq!(edge_bonus(&[vec![id("a"), id("b")]], &[edge]), [0.0]);
    }
}
