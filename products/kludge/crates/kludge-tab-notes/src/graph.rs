//! `G`: the current note's neighbourhood as an indented tree - the note
//! in the centre, its links out (`->`) and in (`<-`), and theirs, to the
//! depth `1` / `2` / `3` set (default 2), each with its counts. A
//! terminal can't draw a force graph; this is the useful part of one.
//!
//! Row kinds (K2): `* ` the root, `-> ` / `<- ` notes, `@ ` a generated
//! repo hub note, `# ` code - a `[[repo:path#symbol]]` target, and below
//! it (one level, while the depth allows) its `uses` neighbours from the
//! code index (`(uses)` / `(used by)`, at most 10 each) - and `? ` a link
//! to a note that doesn't exist (`(missing)`).

use std::collections::{HashMap, HashSet};

use crate::links::{CodeLookup, CodeNode, code_link, link_key, parse_link};
use crate::{NotePayload, extract_wiki_links, hubs};

/// The depth `G` opens with.
pub(crate) const DEFAULT_DEPTH: usize = 2;
/// The deepest `3` goes.
pub(crate) const MAX_DEPTH: usize = 3;
/// `uses` neighbours listed per direction under a code row.
const USES_CAP: usize = 10;

/// Which way a row's link points, seen from its parent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dir {
    Root,
    Out,
    In,
}

/// What a row stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RowKind {
    /// A note (`id` set).
    Note,
    /// A generated repo hub note (`id` set).
    Hub,
    /// A code link's target: `node` when the index knows it; `link` the
    /// `[[...]]` inside as written (for the workspace fallback).
    Code {
        node: Option<CodeNode>,
        link: String,
    },
    /// A `uses` neighbour of the code row above it.
    Uses(CodeNode),
    /// A link to a note that doesn't exist.
    Missing,
}

/// One row of the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GraphRow {
    pub depth: usize,
    pub dir: Dir,
    pub title: String,
    /// The note, for note and hub rows.
    pub id: Option<String>,
    pub out: usize,
    pub inn: usize,
    pub kind: RowKind,
}

impl GraphRow {
    /// The row as drawn: indent, kind mark, title, tail (all ASCII).
    pub fn text(&self) -> String {
        let mark = match (&self.kind, self.dir) {
            (_, Dir::Root) => "* ",
            (RowKind::Hub, _) => "@ ",
            (RowKind::Code { .. } | RowKind::Uses(_), _) => "# ",
            (RowKind::Missing, _) => "? ",
            (RowKind::Note, Dir::Out) => "-> ",
            (RowKind::Note, Dir::In) => "<- ",
        };
        let tail = match &self.kind {
            RowKind::Note | RowKind::Hub => format!("  (out {}, in {})", self.out, self.inn),
            RowKind::Missing => "  (missing)".to_string(),
            RowKind::Code { node: Some(n), .. } => format!("  (line {})", n.line),
            RowKind::Code { node: None, .. } => "  (not in the index)".to_string(),
            RowKind::Uses(_) if self.dir == Dir::Out => "  (uses)".to_string(),
            RowKind::Uses(_) => "  (used by)".to_string(),
        };
        format!("{}{mark}{}{tail}", "   ".repeat(self.depth), self.title)
    }
}

/// One link out of a note.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Edge {
    Note(String),
    Missing(String),
    /// The `[[...]]` inside, and its `(repo, path, symbol)`.
    Code(String, (String, String, String)),
}

/// The links between notes: out (notes, code, missing titles) and in.
pub(crate) struct LinkGraph {
    titles: HashMap<String, String>,
    hubs: HashSet<String>,
    out: HashMap<String, Vec<Edge>>,
    inn: HashMap<String, Vec<String>>,
}

impl LinkGraph {
    /// Over `(id, payload)` pairs.
    pub fn build<'a>(notes: impl IntoIterator<Item = (&'a String, &'a NotePayload)>) -> Self {
        let notes: Vec<_> = notes.into_iter().collect();
        let mut by_title: HashMap<String, String> = HashMap::new();
        let mut titles = HashMap::new();
        let mut hub_ids = HashSet::new();
        for (id, p) in &notes {
            by_title
                .entry(p.title.to_lowercase())
                .or_insert_with(|| (*id).clone());
            titles.insert((*id).clone(), p.title.clone());
            if hubs::is_hub(&p.tags) {
                hub_ids.insert((*id).clone());
            }
        }
        let lower: HashSet<String> = by_title.keys().cloned().collect();
        let mut out: HashMap<String, Vec<Edge>> = HashMap::new();
        let mut inn: HashMap<String, Vec<String>> = HashMap::new();
        for (id, p) in &notes {
            let mut seen = std::collections::BTreeSet::new();
            for link in extract_wiki_links(&p.body_md) {
                let key = link_key(&link);
                if key.is_empty() || !seen.insert(key.clone()) {
                    continue;
                }
                let edge = match by_title.get(&key) {
                    Some(t) if t != *id => Edge::Note(t.clone()),
                    Some(_) => continue,
                    None => match code_link(&link, &lower) {
                        Some(k) => Edge::Code(link.clone(), k),
                        None => Edge::Missing(parse_link(&link).target),
                    },
                };
                if let Edge::Note(t) = &edge {
                    inn.entry(t.clone()).or_default().push((*id).clone());
                }
                out.entry((*id).clone()).or_default().push(edge);
            }
        }
        Self {
            titles,
            hubs: hub_ids,
            out,
            inn,
        }
    }

    fn counts(&self, id: &str) -> (usize, usize) {
        (
            self.out.get(id).map_or(0, Vec::len),
            self.inn.get(id).map_or(0, Vec::len),
        )
    }

    fn row(&self, depth: usize, dir: Dir, id: &str) -> GraphRow {
        let (out, inn) = self.counts(id);
        GraphRow {
            depth,
            dir,
            title: self.titles.get(id).cloned().unwrap_or_default(),
            id: Some(id.to_string()),
            out,
            inn,
            kind: if self.hubs.contains(id) {
                RowKind::Hub
            } else {
                RowKind::Note
            },
        }
    }

    fn plain(depth: usize, dir: Dir, title: String, kind: RowKind) -> GraphRow {
        GraphRow {
            depth,
            dir,
            title,
            id: None,
            out: 0,
            inn: 0,
            kind,
        }
    }

    /// A code link's row, and (while `depth < max`) its `uses` rows.
    fn code_rows(
        depth: usize,
        max: usize,
        link: &str,
        (repo, path, symbol): &(String, String, String),
        code: Option<&dyn CodeLookup>,
        rows: &mut Vec<GraphRow>,
    ) {
        let repo_opt = (!repo.is_empty()).then_some(repo.as_str());
        let node = code.and_then(|c| c.code_node(repo_opt, path, symbol));
        let title = match &node {
            Some(n) => n.label(),
            None => kludge_tab_api::code_links::link_text(repo, path, symbol),
        };
        rows.push(Self::plain(
            depth,
            Dir::Out,
            title,
            RowKind::Code {
                node: node.clone(),
                link: link.to_string(),
            },
        ));
        if depth >= max {
            return;
        }
        if let (Some(c), Some(n)) = (code, node) {
            let (uses, used_by) = c.uses(&n, USES_CAP);
            for (dir, list) in [(Dir::Out, uses), (Dir::In, used_by)] {
                for u in list {
                    rows.push(Self::plain(depth + 1, dir, u.label(), RowKind::Uses(u)));
                }
            }
        }
    }

    fn neighbours(
        &self,
        depth: usize,
        max: usize,
        id: &str,
        skip: &str,
        code: Option<&dyn CodeLookup>,
        rows: &mut Vec<GraphRow>,
    ) {
        for edge in self.out.get(id).into_iter().flatten() {
            match edge {
                Edge::Note(t) if t == skip => {}
                Edge::Note(t) => {
                    rows.push(self.row(depth, Dir::Out, t));
                    if depth < max {
                        self.neighbours(depth + 1, max, t, skip, code, rows);
                    }
                }
                Edge::Missing(title) => {
                    rows.push(Self::plain(
                        depth,
                        Dir::Out,
                        title.clone(),
                        RowKind::Missing,
                    ));
                }
                Edge::Code(link, k) => Self::code_rows(depth, max, link, k, code, rows),
            }
        }
        for src in self.inn.get(id).into_iter().flatten() {
            if src == skip {
                continue;
            }
            rows.push(self.row(depth, Dir::In, src));
            if depth < max {
                self.neighbours(depth + 1, max, src, skip, code, rows);
            }
        }
    }

    /// The tree around `root`, `depth` levels deep (1..=3; the root isn't
    /// repeated below itself). `code` resolves code links and gives their
    /// `uses` edges (`None`: code rows say they are not in the index).
    pub fn tree(&self, root: &str, depth: usize, code: Option<&dyn CodeLookup>) -> Vec<GraphRow> {
        let max = depth.clamp(1, MAX_DEPTH);
        let mut rows = vec![self.row(0, Dir::Root, root)];
        self.neighbours(1, max, root, root, code, &mut rows);
        rows
    }
}

/// The rows a filter keeps: the root, every row whose title holds
/// `query` (case-insensitive), and the parents that lead to one.
pub(crate) fn filter_rows(rows: &[GraphRow], query: &str) -> Vec<usize> {
    let q = query.to_lowercase();
    if q.is_empty() {
        return (0..rows.len()).collect();
    }
    let mut keep = vec![false; rows.len()];
    if !rows.is_empty() {
        keep[0] = true;
    }
    for i in 0..rows.len() {
        if rows[i].title.to_lowercase().contains(&q) {
            keep[i] = true;
            // Walk up to the parents.
            let mut depth = rows[i].depth;
            for j in (0..i).rev() {
                if rows[j].depth < depth {
                    keep[j] = true;
                    depth = rows[j].depth;
                }
            }
        }
    }
    (0..rows.len()).filter(|i| keep[*i]).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::links::CodeHit;

    pub(crate) fn note(title: &str, body: &str, tags: &[&str]) -> NotePayload {
        NotePayload {
            title: title.into(),
            body_md: body.into(),
            tags: tags.iter().map(|t| t.to_string()).collect(),
            pinned: false,
            attachments: Vec::new(),
            category: None,
            created_at: 1,
            updated_at: 1,
            source_path: None,
            conflict: false,
        }
    }

    /// A fake index: `kludge:src/dap.rs#run_actor` at line 40, which uses
    /// `spawn` and is used by `main`.
    pub(crate) struct FakeIndex;

    pub(crate) fn node(sym: &str, line: u32) -> CodeNode {
        CodeNode {
            repo: "kludge".into(),
            path: "src/dap.rs".into(),
            symbol: sym.into(),
            abs: PathBuf::from("/src/kludge/src/dap.rs"),
            line,
        }
    }

    impl CodeLookup for FakeIndex {
        fn files(&self) -> Vec<String> {
            Vec::new()
        }
        fn resolve_file(&self, _: &str) -> Option<PathBuf> {
            None
        }
        fn symbol_line(&self, _: &Path, _: &str) -> Option<u32> {
            None
        }
        fn related(&self, _: &[f32], _: usize) -> Vec<CodeHit> {
            Vec::new()
        }
        fn symbol_in_index(
            &self,
            _: Option<&str>,
            path: &str,
            sym: &str,
        ) -> Option<(PathBuf, u32)> {
            (path.ends_with("dap.rs") && sym == "run_actor")
                .then(|| (PathBuf::from("/src/kludge/src/dap.rs"), 40))
        }
        fn code_node(&self, _: Option<&str>, path: &str, sym: &str) -> Option<CodeNode> {
            (path.ends_with("dap.rs") && sym == "run_actor").then(|| node("run_actor", 40))
        }
        fn uses(&self, n: &CodeNode, _: usize) -> (Vec<CodeNode>, Vec<CodeNode>) {
            if n.symbol == "run_actor" {
                (vec![node("spawn", 10)], vec![node("main", 1)])
            } else {
                (Vec::new(), Vec::new())
            }
        }
    }

    fn graph(notes: &[(String, NotePayload)]) -> LinkGraph {
        LinkGraph::build(notes.iter().map(|(i, p)| (i, p)))
    }

    /// Plan test 5: the graph tree for a 3-note fixture.
    #[test]
    fn the_graph_tree_of_three_notes() {
        let notes = vec![
            (
                "a".to_string(),
                note("Alpha", "to [[Beta]] and [[Nowhere]]", &[]),
            ),
            (
                "b".to_string(),
                note("Beta", "to [[Gamma#Top]] and [[alpha|back]]", &[]),
            ),
            ("c".to_string(), note("Gamma", "to [[Beta]]", &[])),
        ];
        let g = graph(&notes);
        let text: Vec<String> = g.tree("a", 2, None).iter().map(GraphRow::text).collect();
        assert_eq!(
            text,
            vec![
                "* Alpha  (out 2, in 1)",
                "   -> Beta  (out 2, in 2)",
                "      -> Gamma  (out 1, in 1)",
                "      <- Gamma  (out 1, in 1)",
                "   ? Nowhere  (missing)",
                "   <- Beta  (out 2, in 2)",
                "      -> Gamma  (out 1, in 1)",
                "      <- Gamma  (out 1, in 1)",
            ]
        );
        let rows = g.tree("a", 2, None);
        let kept = filter_rows(&rows, "nowh");
        assert_eq!(kept, vec![0, 4]);
        let kept = filter_rows(&rows, "gamma");
        assert_eq!(kept, vec![0, 1, 2, 3, 5, 6, 7]);
        // Depth 1: only the root's own links.
        let one: Vec<String> = g.tree("a", 1, None).iter().map(GraphRow::text).collect();
        assert_eq!(one.len(), 4);
        // Depth 3 goes one further (Gamma's own links under Beta's).
        assert!(g.tree("a", 3, None).len() > rows.len());
    }

    /// K2: a note linking a symbol and a hub -> `#` and `@` rows, the
    /// symbol's `uses` neighbours below it, the targets.
    #[test]
    fn code_and_hub_rows() {
        let notes = vec![
            (
                "d".to_string(),
                note(
                    "Decision: retry",
                    "[[kludge:src/dap.rs#run_actor]] in [[repo: kludge]], see [[gone.rs#x]]",
                    &["decision"],
                ),
            ),
            (
                "h".to_string(),
                note("repo: kludge", "## Notes\n", &["repo:kludge", "generated"]),
            ),
        ];
        let g = graph(&notes);
        let code: &dyn CodeLookup = &FakeIndex;
        let rows = g.tree("d", 2, Some(code));
        let text: Vec<String> = rows.iter().map(GraphRow::text).collect();
        assert_eq!(
            text,
            vec![
                "* Decision: retry  (out 3, in 0)",
                "   # kludge:src/dap.rs#run_actor  (line 40)",
                "      # kludge:src/dap.rs#spawn  (uses)",
                "      # kludge:src/dap.rs#main  (used by)",
                "   @ repo: kludge  (out 0, in 1)",
                "   # gone.rs#x  (not in the index)",
            ]
        );
        assert!(text.iter().all(|t| t.is_ascii()));
        assert_eq!(
            rows[1].kind,
            RowKind::Code {
                node: Some(node("run_actor", 40)),
                link: "kludge:src/dap.rs#run_actor".into(),
            }
        );
        assert_eq!(rows[4].id.as_deref(), Some("h"));
        // Depth 1: the code row doesn't expand.
        assert_eq!(g.tree("d", 1, Some(code)).len(), 4);
    }
}
