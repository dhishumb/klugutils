//! The neighbourhood builder (K3, `docs/plans/kg-slice-3.md` section 1):
//! "top-k chunks near the question" replaced by a small graph
//! neighbourhood - the hybrid hits, the symbols they hold, one hop of
//! `uses` edges, the notes linking those symbols (`notes/code_links`),
//! the notes near the question and the hub of each repo touched - and
//! a packer that fills a token budget cheapest-first (decision notes,
//! signatures, hub layout, chunk bodies). The chat's RAG, `!agent`,
//! `!design`, `kludge kg neighbourhood` and the MCP `neighbourhood` tool
//! all retrieve through this one path, so issei sees what kludge sees.
//!
//! The shape is the session's; B1 completes `uses`, `linked`, `notes`
//! and the ranking bonuses (the first cut builds hits, symbols and
//! hubs). Nothing here touches a tab crate or an agent.

use std::collections::BTreeMap;
use std::path::Path;

use crate::code_links;
use crate::edges::Edge;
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

/// One packed piece: a header line and its body.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Section {
    pub kind: SectionKind,
    pub header: String,
    pub body: String,
    pub tokens: usize,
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
        let chunks = self.sections.iter().filter(|s| s.kind == SectionKind::Chunk).count();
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
    /// The same neighbourhood with `hits` in the caller's order (the
    /// chat's recency blend); the pack follows it.
    pub fn with_hits(mut self, hits: Vec<Hit>) -> Self {
        self.hits = hits;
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
        // (1) linked decision notes, (2) decision hits near the query.
        let mut seen_notes: Vec<&str> = Vec::new();
        for n in self.notes.iter().filter(|n| n.decision) {
            let is_linked = self.linked.iter().any(|l| l.id == n.id);
            if !is_linked {
                continue;
            }
            seen_notes.push(&n.id);
            candidates.push(section(
                SectionKind::Decision,
                format!("--- note: {} (decision, linked) ---", n.title),
                n.snippet.clone(),
            ));
        }
        for n in &self.linked {
            if seen_notes.contains(&n.id.as_str()) {
                continue;
            }
            seen_notes.push(&n.id);
            candidates.push(section(
                SectionKind::Decision,
                format!("--- note: {} (linked) ---", n.title),
                format!("links {}", code_links::link_text(&n.repo, &n.path, &n.symbol)),
            ));
        }
        for n in self.notes.iter().filter(|n| n.decision) {
            if seen_notes.contains(&n.id.as_str()) {
                continue;
            }
            seen_notes.push(&n.id);
            candidates.push(section(
                SectionKind::Decision,
                format!("--- note: {} (decision) ---", n.title),
                n.snippet.clone(),
            ));
        }
        for n in self.notes.iter().filter(|n| !n.decision) {
            if seen_notes.contains(&n.id.as_str()) {
                continue;
            }
            seen_notes.push(&n.id);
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
            candidates.push(section(
                SectionKind::Signature,
                "--- definitions ---".to_string(),
                body.join("\n"),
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
            candidates.push(section(
                SectionKind::HubLayout,
                format!("--- repo: {} ---", h.name),
                body,
            ));
        }
        // (5) chunk bodies in rank order, cut at MAX_CHUNK_LINES.
        for h in &self.hits {
            let header = match h.symbol_label() {
                Some(l) => format!("--- {}/{}  {l} ---", h.repo_name(), h.location()),
                None => format!("--- {}/{} ---", h.repo_name(), h.location()),
            };
            candidates.push(section(SectionKind::Chunk, header, cut_lines(&h.snippet)));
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

    /// The neighbourhood as data (`kludge kg neighbourhood --json`, the
    /// MCP tool's `structuredContent`).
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
                    "score": h.score,
                    "fused": h.fused,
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
        let uses: Vec<serde_json::Value> = self
            .uses
            .iter()
            .map(|e| {
                serde_json::json!({
                    "src": format!("{:?}", e.src),
                    "kind": e.kind,
                    "dst": format!("{:?}", e.dst),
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
        serde_json::json!({
            "query": self.query,
            "hits": hits,
            "symbols": symbols,
            "uses": uses,
            "linked": self.linked,
            "notes": self.notes,
            "hubs": hubs,
            "provenance": self.provenance(),
        })
    }
}

fn section(kind: SectionKind, header: String, body: String) -> Section {
    let tokens = est_tokens(&header) + est_tokens(&body) + 2;
    Section {
        kind,
        header,
        body,
        tokens,
    }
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
fn repo_name(root: &str) -> &str {
    Path::new(root)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(root)
}

impl Index {
    /// The graph neighbourhood of `query`: one embed, then the symbols,
    /// edges, notes and hubs around the hits. Blocks on the embed -
    /// workers only. The first cut (the session's shape commit) fills
    /// `hits`, `symbols`, `linked` and `hubs`; B1 adds `uses`, `notes`
    /// and the rank bonuses.
    pub fn neighbourhood(
        &self,
        query: &str,
        opts: &NeighbourhoodOpts,
    ) -> Result<Neighbourhood, String> {
        let hits = match &opts.repo {
            Some(root) => {
                let root = root.clone();
                self.search_where(query, opts.top_k, opts.top_k * 4, &|h: &Hit| {
                    h.repo_root == root
                })?
            }
            None => self.search(query, opts.top_k)?,
        };
        let mut n = Neighbourhood {
            query: query.to_string(),
            ..Default::default()
        };
        // The definitions each chunk holds whole.
        for h in &hits {
            for s in self.symbols_in(&h.repo_root, &h.path) {
                let inside = s.start >= h.start_line && s.end <= h.end_line;
                let named = h.symbol.as_deref() == Some(s.qualname.as_str());
                if (inside || named)
                    && !n
                        .symbols
                        .iter()
                        .any(|x| x.path == s.path && x.qualname == s.qualname && x.repo == s.repo)
                {
                    n.symbols.push(s);
                }
            }
        }
        // Notes linking those symbols, then the hits' files.
        let rows = code_links::rows_from(
            self.kv
                .iter_prefix(code_links::TABLE, b"")
                .unwrap_or_default()
                .into_iter()
                .filter(|(k, _)| k.as_slice() != code_links::GEN_KEY)
                .collect(),
        );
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
        Ok(n)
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
mod tests {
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
        }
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
                hit("api", "app/main.py", Some("handler"), "def handler():\n    return 1\n"),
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
            [SectionKind::Decision, SectionKind::Chunk, SectionKind::Chunk]
        );
        assert!(all.sections[0].header.contains("(decision, linked)"));
        assert!(all.sections[2].body.ends_with("... (20 more lines)"));
        assert_eq!(all.per_repo, [("api".to_string(), 1), ("web".to_string(), 1)]);
        assert_eq!(all.left_out, 0);
        assert!(all.summary().starts_with("2 snippets (api 1, web 1), 1 decision note, 0 hubs, ~"));

        let small = n.pack(all.sections[0].tokens + all.sections[1].tokens);
        assert_eq!(small.sections.len(), 2);
        assert_eq!(small.left_out, 1);
        assert!(small.summary().ends_with(", 1 left out"));
        assert!(n.provenance().contains(&"note: Decision: retries".to_string()));
        assert_eq!(n.links(), ["web:web/http.py"]);
        let j = n.to_json();
        assert_eq!(j["hits"].as_array().unwrap().len(), 2);
        assert_eq!(j["linked"][0]["symbol"], "Client.get");
    }
}
