//! `G`: the current note's neighbourhood as an indented tree - the note
//! in the centre, its links out (`->`) and in (`<-`), and theirs, two
//! levels deep, each with its counts. A terminal can't draw a force
//! graph; this is the useful part of one.

use std::collections::HashMap;

use crate::extract_wiki_links;
use crate::links::link_key;

/// Which way a row's link points, seen from its parent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dir {
    Root,
    Out,
    In,
}

/// One row of the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GraphRow {
    pub depth: usize,
    pub dir: Dir,
    pub title: String,
    /// `None`: a link to a note that doesn't exist.
    pub id: Option<String>,
    pub out: usize,
    pub inn: usize,
}

impl GraphRow {
    /// The row as drawn: indent, arrow, title, counts (all ASCII).
    pub fn text(&self) -> String {
        let arrow = match self.dir {
            Dir::Root => "* ",
            Dir::Out => "-> ",
            Dir::In => "<- ",
        };
        let counts = match self.id {
            Some(_) => format!("  (out {}, in {})", self.out, self.inn),
            None => "  (missing)".to_string(),
        };
        format!("{}{arrow}{}{counts}", "   ".repeat(self.depth), self.title)
    }
}

/// The links between notes: out (resolved ids, or missing titles) and in.
pub(crate) struct LinkGraph {
    titles: HashMap<String, String>,
    out: HashMap<String, Vec<Result<String, String>>>,
    inn: HashMap<String, Vec<String>>,
}

impl LinkGraph {
    /// Over `(id, title, body)` triples.
    pub fn build<'a>(
        notes: impl IntoIterator<Item = (&'a String, &'a String, &'a String)>,
    ) -> Self {
        let notes: Vec<_> = notes.into_iter().collect();
        let mut by_title: HashMap<String, String> = HashMap::new();
        let mut titles = HashMap::new();
        for (id, title, _) in &notes {
            by_title
                .entry(title.to_lowercase())
                .or_insert_with(|| (*id).clone());
            titles.insert((*id).clone(), (*title).clone());
        }
        let mut out: HashMap<String, Vec<Result<String, String>>> = HashMap::new();
        let mut inn: HashMap<String, Vec<String>> = HashMap::new();
        for (id, _, body) in &notes {
            let mut seen = std::collections::BTreeSet::new();
            for link in extract_wiki_links(body) {
                let key = link_key(&link);
                if key.is_empty() || !seen.insert(key.clone()) {
                    continue;
                }
                let edge = match by_title.get(&key) {
                    Some(t) if t != *id => Ok(t.clone()),
                    Some(_) => continue,
                    None => Err(crate::links::parse_link(&link).target),
                };
                if let Ok(t) = &edge {
                    inn.entry(t.clone()).or_default().push((*id).clone());
                }
                out.entry((*id).clone()).or_default().push(edge);
            }
        }
        Self { titles, out, inn }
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
        }
    }

    fn missing(&self, depth: usize, title: &str) -> GraphRow {
        GraphRow {
            depth,
            dir: Dir::Out,
            title: title.to_string(),
            id: None,
            out: 0,
            inn: 0,
        }
    }

    fn neighbours(
        &self,
        depth: usize,
        id: &str,
        skip: &str,
        rows: &mut Vec<GraphRow>,
        deeper: bool,
    ) {
        for edge in self.out.get(id).into_iter().flatten() {
            match edge {
                Ok(t) if t == skip => {}
                Ok(t) => {
                    rows.push(self.row(depth, Dir::Out, t));
                    if deeper {
                        self.neighbours(depth + 1, t, skip, rows, false);
                    }
                }
                Err(title) => rows.push(self.missing(depth, title)),
            }
        }
        for src in self.inn.get(id).into_iter().flatten() {
            if src == skip {
                continue;
            }
            let mut r = self.row(depth, Dir::In, src);
            r.dir = Dir::In;
            rows.push(r);
            if deeper {
                self.neighbours(depth + 1, src, skip, rows, false);
            }
        }
    }

    /// The tree around `root`, two levels deep (the root isn't repeated
    /// below itself).
    pub fn tree(&self, root: &str) -> Vec<GraphRow> {
        let mut rows = vec![self.row(0, Dir::Root, root)];
        self.neighbours(1, root, root, &mut rows, true);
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
mod tests {
    use super::*;

    /// Plan test 5: the graph tree for a 3-note fixture.
    #[test]
    fn the_graph_tree_of_three_notes() {
        let notes = [
            (
                "a".to_string(),
                "Alpha".to_string(),
                "to [[Beta]] and [[Nowhere]]".to_string(),
            ),
            (
                "b".to_string(),
                "Beta".to_string(),
                "to [[Gamma#Top]] and [[alpha|back]]".to_string(),
            ),
            (
                "c".to_string(),
                "Gamma".to_string(),
                "to [[Beta]]".to_string(),
            ),
        ];
        let g = LinkGraph::build(notes.iter().map(|(i, t, b)| (i, t, b)));
        let text: Vec<String> = g.tree("a").iter().map(GraphRow::text).collect();
        assert_eq!(
            text,
            vec![
                "* Alpha  (out 2, in 1)",
                "   -> Beta  (out 2, in 2)",
                "      -> Gamma  (out 1, in 1)",
                "      <- Gamma  (out 1, in 1)",
                "   -> Nowhere  (missing)",
                "   <- Beta  (out 2, in 2)",
                "      -> Gamma  (out 1, in 1)",
                "      <- Gamma  (out 1, in 1)",
            ]
        );
        let rows = g.tree("a");
        let kept = filter_rows(&rows, "nowh");
        assert_eq!(kept, vec![0, 4]);
        let kept = filter_rows(&rows, "gamma");
        assert_eq!(kept, vec![0, 1, 2, 3, 5, 6, 7]);
    }
}
