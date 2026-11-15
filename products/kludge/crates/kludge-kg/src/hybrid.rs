//! Hybrid search: the vector list (cosine) and the full-text list
//! (`fts_kg_chunks`, BM25 over path / symbol / content) fused by
//! reciprocal rank, then the chunks of a symbol the query names exactly
//! lifted to the top.

use std::collections::{HashMap, HashSet};

use kludge_storage::KG_CHUNKS_TEXT;

use crate::index::{CHUNKS_TREE, ChunkPayload, Hit, Index, MAX_FILTERED_FETCH};

/// The `k` in reciprocal-rank fusion: `1 / (K + rank)`.
const RRF_K: f32 = 60.0;
/// Added to the fused score of a chunk tagged with a symbol the query
/// names exactly: it outranks any fusion score (at most 2 / 61).
const NAME_BOOST: f32 = 1.0;
/// Names looked up per query, at most.
const MAX_NAMED: usize = 8;

/// Words a query is full of that say nothing about code.
const STOP_WORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "been", "but", "by", "can", "could", "did", "do",
    "does", "for", "from", "had", "has", "have", "how", "i", "if", "in", "into", "is", "it", "its",
    "me", "my", "no", "not", "of", "on", "or", "our", "should", "so", "some", "such", "than",
    "that", "the", "their", "them", "then", "there", "these", "they", "this", "those", "to", "too",
    "up", "us", "was", "we", "were", "what", "when", "where", "which", "while", "who", "why",
    "will", "with", "would", "you", "your", "all", "any", "about", "also", "just", "only", "very",
    "here", "show", "find", "get", "code", "file", "files", "use", "used", "using", "make", "work",
    "works", "does", "done",
];

fn is_stop(w: &str) -> bool {
    STOP_WORDS.contains(&w.to_lowercase().as_str())
}

/// The words of `query` worth a full-text match (stop words and single
/// letters dropped), space-joined: what a `search_any` (any word) over a
/// full-text index takes.
pub fn text_terms(query: &str) -> String {
    query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| w.chars().count() >= 2 && !is_stop(w))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The identifiers `query` names (`[A-Za-z_][A-Za-z0-9_.]*`, three
/// characters or more, not a stop word), in order, once each.
fn identifiers(query: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in query.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.')) {
        let t = raw.trim_matches('.');
        let ok = t.len() >= 3
            && t.chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && !is_stop(t);
        if ok && !out.iter().any(|o| o == t) {
            out.push(t.to_string());
        }
        if out.len() >= MAX_NAMED {
            break;
        }
    }
    out
}

/// A hit with its chunk id.
type Cand = (String, Hit);

/// A search's hits and, when the vector half failed (the embed, or the
/// vector search itself) and only the full-text half answered, why
/// ([`vectors_unavailable_line`] says it).
#[derive(Clone, Debug, Default)]
pub struct Searched {
    pub hits: Vec<Hit>,
    /// The embed's or the vector search's error when the hits are
    /// full-text matches only.
    pub vectors_unavailable: Option<String>,
}

/// The line every caller shows over text-only results:
/// `vectors unavailable: <reason>; text matches only`.
pub fn vectors_unavailable_line(reason: &str) -> String {
    format!("vectors unavailable: {reason}; text matches only")
}

/// A failed vector search's reason as the store gave it (the
/// `vec search: ` this module puts in front dropped): `sqlite search:
/// `coder/index/chunks` holds 768-dim embeddings, the query has 384`,
/// `re-embedding for <model>: n/m`.
pub(crate) fn store_reason(e: &str) -> String {
    e.strip_prefix("vec search: ").unwrap_or(e).to_string()
}

impl Index {
    /// The `top_k` best chunks for `query`: vector and full-text lists
    /// fused (see the module doc). Blocks on the embed: workers only.
    pub fn search(&self, query: &str, top_k: usize) -> Result<Vec<Hit>, String> {
        self.search_where(query, top_k, top_k * 4, &|_| true)
    }

    /// The same as [`Index::search`]: the vector + full-text + exact-name
    /// search covers what the symbol-mining second hop did (kept for the
    /// `!agent` callers; `[coder] multihop_retrieval` is ignored).
    pub fn search_multihop(&self, query: &str, top_k: usize) -> Result<Vec<Hit>, String> {
        self.search(query, top_k)
    }

    /// Up to `want` hits that pass `accept` (a root / path filter), best
    /// first. Embeds once; both lists are filtered (each widening, x4
    /// per round up to [`MAX_FILTERED_FETCH`], until it holds
    /// `max(4 * want, fetch)` accepted hits or the table runs out) - so a
    /// small root in a store holding several big ones still fills its
    /// page.
    pub fn search_where(
        &self,
        query: &str,
        want: usize,
        fetch: usize,
        accept: &dyn Fn(&Hit) -> bool,
    ) -> Result<Vec<Hit>, String> {
        if want == 0 {
            return Ok(Vec::new());
        }
        let q = self.embedder.embed(query)?;
        self.search_where_vec(query, &q, want, fetch, accept)
    }

    /// [`Index::search_where`] that survives a failed vector half - the
    /// embed, or the vector search itself (another dimension, a table
    /// being re-embedded, any store error): the full-text and exact-name
    /// halves still answer, and `vectors_unavailable` says why the
    /// vector half is missing. That error with no text match either is
    /// the `Err`.
    pub fn search_where_or_text(
        &self,
        query: &str,
        want: usize,
        fetch: usize,
        accept: &dyn Fn(&Hit) -> bool,
    ) -> Result<Searched, String> {
        if want == 0 {
            return Ok(Searched::default());
        }
        let failed = match self.embedder.embed(query) {
            Ok(q) => match self.search_where_vec(query, &q, want, fetch, accept) {
                Ok(hits) => {
                    return Ok(Searched {
                        hits,
                        vectors_unavailable: None,
                    });
                }
                Err(e) => store_reason(&e),
            },
            Err(e) => e,
        };
        let hits = self.text_only(query, want, fetch, accept);
        if hits.is_empty() {
            return Err(failed);
        }
        Ok(Searched {
            hits,
            vectors_unavailable: Some(failed),
        })
    }

    /// The full-text and exact-name halves of the search, no vector.
    pub(crate) fn text_only(
        &self,
        query: &str,
        want: usize,
        fetch: usize,
        accept: &dyn Fn(&Hit) -> bool,
    ) -> Vec<Hit> {
        if want == 0 {
            return Vec::new();
        }
        let partial = self.partial_roots();
        let accept = &|h: &Hit| !partial.contains(&h.repo_root) && accept(h);
        let pool = (want * 4).max(fetch).max(1);
        let text = self.text_candidates(query, pool, accept);
        let named = self.named_chunks(query, &[], &text, accept);
        fuse(Vec::new(), text, named, want)
    }

    /// [`Index::search_where`] over a query vector already embedded (the
    /// neighbourhood embeds once for the code and the notes).
    pub(crate) fn search_where_vec(
        &self,
        query: &str,
        q: &[f32],
        want: usize,
        fetch: usize,
        accept: &dyn Fn(&Hit) -> bool,
    ) -> Result<Vec<Hit>, String> {
        if want == 0 {
            return Ok(Vec::new());
        }
        // A root whose first run has not finished is left out until it
        // has (a run cut short would otherwise answer with half a root).
        let partial = self.partial_roots();
        let accept = &|h: &Hit| !partial.contains(&h.repo_root) && accept(h);
        let pool = (want * 4).max(fetch).max(1);
        let vec = self.vector_candidates(q, pool, fetch.max(want), accept)?;
        let text = self.text_candidates(query, pool, accept);
        let named = self.named_chunks(query, &vec, &text, accept);
        Ok(fuse(vec, text, named, want))
    }

    /// Up to `pool` vector hits that pass `accept`, nearest first; the
    /// first round fetches `first`.
    pub(crate) fn vector_candidates(
        &self,
        q: &[f32],
        pool: usize,
        first: usize,
        accept: &dyn Fn(&Hit) -> bool,
    ) -> Result<Vec<Cand>, String> {
        let mut k = first.max(pool).min(MAX_FILTERED_FETCH);
        loop {
            let raw = self
                .vec
                .search(CHUNKS_TREE, q, k)
                .map_err(|e| format!("vec search: {e}"))?;
            let got = raw.len();
            let kept: Vec<Cand> = raw
                .into_iter()
                .filter_map(|h| {
                    let p = serde_json::from_value::<ChunkPayload>(h.payload).ok()?;
                    Some((h.id, p.into_hit(1.0 - h.distance)))
                })
                .filter(|(_, h)| accept(h))
                .take(pool)
                .collect();
            if kept.len() >= pool || got < k || k >= MAX_FILTERED_FETCH {
                return Ok(kept);
            }
            k = (k * 4).min(MAX_FILTERED_FETCH);
        }
    }

    /// Up to `pool` full-text hits that pass `accept`, best first (empty
    /// without a full-text index, or with nothing worth matching).
    fn text_candidates(
        &self,
        query: &str,
        pool: usize,
        accept: &dyn Fn(&Hit) -> bool,
    ) -> Vec<Cand> {
        let Some(ts) = self.text() else {
            return Vec::new();
        };
        let terms = text_terms(query);
        if terms.is_empty() {
            return Vec::new();
        }
        let mut limit = pool.min(MAX_FILTERED_FETCH);
        loop {
            let hits = ts
                .search_any(KG_CHUNKS_TEXT, &terms, limit)
                .unwrap_or_default();
            let got = hits.len();
            let kept: Vec<Cand> = hits
                .into_iter()
                .filter_map(|t| self.chunk_hit(&t.id))
                .filter(|(_, h)| accept(h))
                .take(pool)
                .collect();
            if kept.len() >= pool || got < limit || limit >= MAX_FILTERED_FETCH {
                return kept;
            }
            limit = (limit * 4).min(MAX_FILTERED_FETCH);
        }
    }

    pub(crate) fn chunk_hit(&self, id: &str) -> Option<Cand> {
        let v = self.kv.get(CHUNKS_TREE, id.as_bytes()).ok().flatten()?;
        let p = serde_json::from_slice::<ChunkPayload>(&v).ok()?;
        Some((id.to_string(), p.into_hit(0.0)))
    }

    /// The `(repo, path, qualname)` of every symbol a query identifier
    /// names exactly (qualname first, else name), and the accepted
    /// chunks tagged with one of them that neither list holds.
    fn named_chunks(
        &self,
        query: &str,
        vec: &[Cand],
        text: &[Cand],
        accept: &dyn Fn(&Hit) -> bool,
    ) -> Named {
        let mut named = Named::default();
        for tok in identifiers(query) {
            let mut found = self.named(b'q', &tok, None);
            if found.is_empty() {
                found = self.named(b'n', &tok, None);
            }
            for (_, sym) in found {
                if let Some(s) = sym {
                    named
                        .spans
                        .entry((s.repo.clone(), s.path.clone()))
                        .or_default()
                        .push(Span {
                            start: s.start,
                            end: s.end,
                            qualname: s.qualname.clone(),
                            kind: s.kind.as_str().to_string(),
                        });
                    named.symbols.insert((s.repo, s.path, s.qualname));
                }
            }
        }
        if named.symbols.is_empty() {
            return named;
        }
        let have: HashSet<&str> = vec.iter().chain(text).map(|(id, _)| id.as_str()).collect();
        let covered: HashSet<(String, String, String)> = vec
            .iter()
            .chain(text)
            .filter_map(|(_, h)| named.names(h))
            .map(|q| (q.0.to_string(), q.1.to_string(), q.2.to_string()))
            .collect();
        let Some(ts) = self.text() else {
            return named;
        };
        let mut extra = Vec::new();
        for key in named.symbols.iter().filter(|k| !covered.contains(*k)) {
            for t in ts.search(KG_CHUNKS_TEXT, &key.2, 50).unwrap_or_default() {
                if have.contains(t.id.as_str()) || extra.iter().any(|(id, _): &Cand| *id == t.id) {
                    continue;
                }
                if let Some((id, h)) = self.chunk_hit(&t.id)
                    && h.repo_root == key.0
                    && h.path == key.1
                    && named
                        .names(&h)
                        .is_some_and(|(_, _, q, _)| q == key.2.as_str())
                    && accept(&h)
                {
                    extra.push((id, h));
                }
            }
        }
        named.extra = extra;
        named
    }
}

/// A named symbol's lines in its file.
struct Span {
    start: u32,
    end: u32,
    qualname: String,
    kind: String,
}

#[derive(Default)]
struct Named {
    symbols: HashSet<(String, String, String)>,
    /// Each named symbol's lines, by `(repo, path)`: a chunk holding
    /// them whole (a short class's one chunk, holding its methods) is
    /// that symbol's hit too.
    spans: HashMap<(String, String), Vec<Span>>,
    /// Their chunks neither list found.
    extra: Vec<Cand>,
}

impl Named {
    /// The named symbol `h` is: the one it is tagged with, else the one
    /// whose lines it contains (the innermost: the shortest span) -
    /// `(repo, path, qualname, span)`, the span only for a contained one.
    fn names<'a>(&'a self, h: &'a Hit) -> Option<(&'a str, &'a str, &'a str, Option<&'a Span>)> {
        if let Some(q) = h.symbol.as_deref()
            && self
                .symbols
                .contains(&(h.repo_root.clone(), h.path.clone(), q.to_string()))
        {
            return Some((&h.repo_root, &h.path, q, None));
        }
        self.spans
            .get(&(h.repo_root.clone(), h.path.clone()))?
            .iter()
            .filter(|s| h.start_line <= s.start && s.end <= h.end_line)
            .min_by_key(|s| s.end - s.start)
            .map(|s| {
                (
                    h.repo_root.as_str(),
                    h.path.as_str(),
                    s.qualname.as_str(),
                    Some(s),
                )
            })
    }
}

/// Reciprocal-rank fusion of ranked lists of `(id, item)`: one entry per
/// id, in first-seen order, with `1 / (RRF_K + rank)` summed over the
/// lists holding it (a list passed with `false` joins the entries but
/// adds no score); `merge` folds a later copy of an id into the first.
/// The code search and the neighbourhood's notes both fuse through it.
pub(crate) fn rrf<T>(
    lists: Vec<(Vec<(String, T)>, bool)>,
    mut merge: impl FnMut(&mut T, T),
) -> Vec<(String, T, f32)> {
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<(String, T, f32)> = Vec::new();
    for (list, ranked) in lists {
        for (rank, (id, item)) in list.into_iter().enumerate() {
            let add = if ranked {
                1.0 / (RRF_K + rank as f32 + 1.0)
            } else {
                0.0
            };
            match at.get(&id) {
                Some(&i) => {
                    merge(&mut out[i].1, item);
                    out[i].2 += add;
                }
                None => {
                    at.insert(id.clone(), out.len());
                    out.push((id, item, add));
                }
            }
        }
    }
    out
}

/// Reciprocal-rank fusion of the two lists, the named symbols' chunks
/// lifted, best `want` first (ties by cosine).
fn fuse(vec: Vec<Cand>, text: Vec<Cand>, mut named: Named, want: usize) -> Vec<Hit> {
    // The named chunks no list found rank by their name alone.
    let extra = std::mem::take(&mut named.extra);
    let fused = rrf(
        vec![(vec, true), (text, true), (extra, false)],
        |e: &mut Hit, h: Hit| e.score = e.score.max(h.score),
    );
    let mut out: Vec<Hit> = fused
        .into_iter()
        .map(|(_, h, f)| Hit { fused: f, ..h })
        .collect();
    for h in &mut out {
        let inner = match named.names(h) {
            None => continue,
            Some((_, _, _, None)) => None,
            Some((_, _, q, Some(span))) => {
                Some((q.to_string(), span.kind.clone(), (span.start, span.end)))
            }
        };
        h.fused += NAME_BOOST;
        // A chunk holding the named symbol reports it and its lines (the
        // snippet stays the chunk's).
        if let Some((q, kind, lines)) = inner {
            if h.symbol.as_deref() != Some(q.as_str()) {
                h.symbol_lines = Some(lines);
            }
            h.symbol = Some(q);
            h.kind = Some(kind);
        }
    }
    out.sort_by(|a, b| {
        b.fused
            .partial_cmp(&a.fused)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(
                b.score
                    .partial_cmp(&a.score)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
            .then_with(|| a.path.cmp(&b.path))
            .then(a.start_line.cmp(&b.start_line))
    });
    out.truncate(want);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::canonical_root;
    use crate::index::test_support::{index, repo};

    #[test]
    fn query_words_and_identifiers() {
        assert_eq!(text_terms("where is the user loaded?"), "user loaded");
        assert_eq!(
            identifiers("why does UserRepo.find call load_user and x"),
            vec!["UserRepo.find", "call", "load_user"]
        );
        assert!(identifiers("1abc").is_empty());
    }

    /// Six chunks share most query words with the fake embedder, so
    /// the vector list ranks `lookup_account` after them; the query names
    /// it, and it comes first.
    #[test]
    fn a_query_naming_a_symbol_puts_its_chunk_first() {
        let (ix, _db) = index();
        let words = "fetch the user record now please and then stop when it is done";
        let filler = format!("    return '{words}'\n");
        let mut files: Vec<(String, String)> = (0..6)
            .map(|i| (format!("f{i}.py"), format!("def f{i}():\n{filler}")))
            .collect();
        files.push((
            "e.py".into(),
            "def lookup_account(n):\n    return n\n".into(),
        ));
        let refs: Vec<(&str, &str)> = files
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let r = repo("named", &refs);
        ix.index_repo(&r).unwrap();
        let q = format!("{words} lookup_account");
        let q = q.as_str();
        // The vector list alone: lookup_account is fourth or later.
        let qv = ix.embedder.embed(q).unwrap();
        let vec_only = ix.vector_candidates(&qv, 20, 20, &|_| true).unwrap();
        let pos = vec_only
            .iter()
            .position(|(_, h)| h.symbol.as_deref() == Some("lookup_account"));
        assert!(
            pos.is_none_or(|p| p >= 3),
            "the fake must rank it low: {pos:?}"
        );
        let hits = ix.search(q, 3).unwrap();
        assert_eq!(
            hits[0].symbol.as_deref(),
            Some("lookup_account"),
            "{hits:?}"
        );
        assert_eq!(hits[0].kind.as_deref(), Some("function"));
        assert!(hits[0].fused > 1.0);
        let _ = std::fs::remove_dir_all(r);
    }

    /// A word only the full-text index finds: every chunk's embedded
    /// header says `function`, so the vector list is full of near ties
    /// and the long chunk holding the rare word ranks low in it; the
    /// full-text list puts it first, and it reaches the top k.
    #[test]
    fn a_term_only_full_text_finds_reaches_the_top_k() {
        let (ix, _db) = index();
        let mut files: Vec<(String, String)> = (0..30)
            .map(|i| (format!("f{i}.py"), format!("def f{i}():\n    return {i}\n")))
            .collect();
        let words: String = (0..60).map(|i| format!(" w{i}")).collect();
        files.push((
            "zz.py".into(),
            format!("def unrelated():\n    x = 'kafkaesque{words}'\n    return x\n"),
        ));
        let refs: Vec<(&str, &str)> = files
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let r = repo("ftsonly", &refs);
        ix.index_repo(&r).unwrap();
        let q = "function kafkaesque";
        let qv = ix.embedder.embed(q).unwrap();
        let vec_only = ix.vector_candidates(&qv, 5, 5, &|_| true).unwrap();
        assert!(
            vec_only.iter().all(|(_, h)| h.path != "zz.py"),
            "{vec_only:?}"
        );
        let hits = ix.search(q, 5).unwrap();
        assert!(hits.iter().any(|h| h.path == "zz.py"), "{hits:?}");
        let _ = std::fs::remove_dir_all(r);
    }

    /// K2 1a: a short class is one chunk tagged with the class; a query
    /// naming one of its methods still lifts it, and the hit reports the
    /// method (the snippet stays the class chunk).
    #[test]
    fn a_method_inside_a_short_class_is_found_by_name() {
        let (ix, _db) = index();
        let class = "class UserRepo:\n    \"\"\"Rows of users.\"\"\"\n\n    def __init__(self, db):\n        self.db = db\n        self.cache = {}\n\n    def find(self, uid):\n        if uid in self.cache:\n            return self.cache[uid]\n        row = self.db.get(uid)\n        self.cache[uid] = row\n        return row\n\n    def save(self, row):\n        self.db.put(row)\n        self.cache.pop(row.id, None)\n        return row\n";
        assert_eq!(class.lines().count(), 18);
        let words = "find the user record in the repository cache and return it";
        let mut files: Vec<(String, String)> = (0..8)
            .map(|i| {
                (
                    format!("f{i}.py"),
                    format!("def f{i}():\n    return '{words}'\n"),
                )
            })
            .collect();
        files.push(("users.py".into(), class.into()));
        let refs: Vec<(&str, &str)> = files
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let r = repo("short-class", &refs);
        ix.index_repo(&r).unwrap();
        // One chunk for the whole class, tagged with the class.
        let root = canonical_root(&r).display().to_string();
        let syms = ix.symbols_in(&root, "users.py");
        assert_eq!(syms.len(), 4, "{syms:?}");
        let hits = ix.search(&format!("{words} UserRepo.find"), 3).unwrap();
        let h = &hits[0];
        assert_eq!(h.symbol.as_deref(), Some("UserRepo.find"), "{hits:?}");
        assert_eq!(h.kind.as_deref(), Some("method"));
        assert_eq!(h.path, "users.py");
        assert_eq!((h.start_line, h.end_line), (1, 18), "the class chunk");
        assert!(h.snippet.starts_with("class UserRepo:"), "{}", h.snippet);
        assert!(h.fused > 1.0);
        assert_eq!(h.symbol_label().as_deref(), Some("method UserRepo.find"));
        // K3 6c: the hit shows the method's own lines, the snippet stays
        // the chunk.
        assert_eq!(h.symbol_lines, Some((8, 13)), "{h:?}");
        assert_eq!(h.location(), "users.py:8-13");
        assert_eq!(h.row_label(), "method UserRepo.find  users.py:8-13");
        // A chunk tagged with the named symbol itself keeps its lines.
        let tagged = ix.search(&format!("{words} UserRepo"), 3).unwrap();
        let t = tagged.iter().find(|h| h.path == "users.py").unwrap();
        assert_eq!(t.symbol.as_deref(), Some("UserRepo"));
        assert_eq!(t.symbol_lines, None);
        assert_eq!(t.location(), "users.py:1-18");
        let _ = std::fs::remove_dir_all(r);
    }

    /// The root filter applies to both lists and to the named chunks.
    #[test]
    fn the_repo_filter_applies_to_both_lists() {
        let (ix, _db) = index();
        let a = repo(
            "fa",
            &[("a.py", "def load_user(uid):\n    return 'kafkaesque'\n")],
        );
        let b = repo(
            "fb",
            &[("b.py", "def load_user(uid):\n    return 'kafkaesque'\n")],
        );
        ix.index_repo(&a).unwrap();
        ix.index_repo(&b).unwrap();
        let ca = canonical_root(&a);
        let hits = ix
            .search_where("load_user kafkaesque", 5, 5, &|h| {
                h.abs_path().starts_with(&ca)
            })
            .unwrap();
        assert!(!hits.is_empty());
        assert!(
            hits.iter().all(|h| h.abs_path().starts_with(&ca)),
            "{hits:?}"
        );
        let both = ix.search("load_user kafkaesque", 5).unwrap();
        assert_eq!(both.len(), 2);
        let _ = (std::fs::remove_dir_all(a), std::fs::remove_dir_all(b));
    }

    /// An embedder that is down.
    struct Down;
    impl crate::Embedder for Down {
        fn embed(&self, _: &str) -> Result<Vec<f32>, String> {
            Err("embedder down".into())
        }
        fn embed_if_resident(&self, t: &str) -> Result<Vec<f32>, String> {
            self.embed(t)
        }
        fn is_resident(&self) -> bool {
            false
        }
        fn unavailable_reason(&self) -> Option<String> {
            Some("embedder down".into())
        }
    }

    /// A failed embed keeps the full-text half: the text hits come back
    /// with the reason, the neighbourhood's notes too; with no text match
    /// either, the embed's error is the answer.
    #[test]
    fn a_failing_embedder_leaves_the_text_matches_and_says_so() {
        use kludge_storage::VectorStore;
        let (ix, db) = index();
        let r = repo(
            "down",
            &[
                (
                    "auth.py",
                    "def login(user):\n    return check_token(user)\n",
                ),
                ("other.py", "def unrelated():\n    return 1\n"),
            ],
        );
        ix.index_repo(&r).unwrap();
        db.upsert(
            kludge_storage::NOTES_TABLE,
            &[kludge_storage::VectorRow {
                id: "n1".into(),
                embedding: crate::HashEmbedder::vector("token rotation"),
                payload: serde_json::json!({
                    "title": "Token rotation",
                    "body_md": "rotate the token weekly",
                    "tags": [],
                }),
            }],
        )
        .unwrap();
        let down = Index::new(
            db.clone(),
            db.clone(),
            std::sync::Arc::new(Down),
            kludge_config::CoderIndexConfig::default(),
        );
        assert_eq!(
            down.search("login token", 5).err().as_deref(),
            Some("embedder down")
        );
        let s = down
            .search_where_or_text("login token", 5, 20, &|_| true)
            .unwrap();
        assert_eq!(s.vectors_unavailable.as_deref(), Some("embedder down"));
        assert_eq!(s.hits[0].path, "auth.py", "{:?}", s.hits);
        assert!(s.hits.iter().all(|h| h.score == 0.0));
        assert_eq!(
            vectors_unavailable_line("embedder down"),
            "vectors unavailable: embedder down; text matches only"
        );
        let n = down
            .neighbourhood("login token", &crate::NeighbourhoodOpts::default())
            .unwrap();
        assert_eq!(n.vectors_unavailable.as_deref(), Some("embedder down"));
        assert_eq!(n.hits[0].path, "auth.py");
        assert_eq!(n.notes[0].title, "Token rotation", "{:?}", n.notes);
        // Nothing the text side knows: the error.
        assert_eq!(
            down.search_where_or_text("zebra quokka", 5, 20, &|_| true)
                .map(|s| s.hits.len()),
            Err("embedder down".into())
        );
        assert!(
            down.neighbourhood("zebra quokka", &crate::NeighbourhoodOpts::default())
                .is_err()
        );
        // A working embedder says nothing.
        let ok = ix
            .search_where_or_text("login token", 5, 20, &|_| true)
            .unwrap();
        assert_eq!(ok.vectors_unavailable, None);
        let _ = std::fs::remove_dir_all(r);
    }

    /// An embedder that works, at another dimension than the index's.
    struct OtherDim;
    impl crate::Embedder for OtherDim {
        fn embed(&self, _: &str) -> Result<Vec<f32>, String> {
            Ok(vec![0.5; 3])
        }
        fn embed_if_resident(&self, t: &str) -> Result<Vec<f32>, String> {
            self.embed(t)
        }
        fn is_resident(&self) -> bool {
            true
        }
        fn unavailable_reason(&self) -> Option<String> {
            None
        }
    }

    /// The embed works but the vector search fails - the chunks are
    /// another dimension, or the table is busy re-embedding: the
    /// tolerant search and the neighbourhood keep the text matches with
    /// the store's reason; the strict search stays loud; nothing on the
    /// text side either is the store's error.
    #[test]
    fn a_failing_vector_search_leaves_the_text_matches_and_says_so() {
        use kludge_storage::VectorStore;
        let (ix, db) = index();
        let r = repo(
            "vecfail",
            &[
                (
                    "auth.py",
                    "def login(user):\n    return check_token(user)\n",
                ),
                ("other.py", "def unrelated():\n    return 1\n"),
            ],
        );
        ix.index_repo(&r).unwrap();
        let other = Index::new(
            db.clone(),
            db.clone(),
            std::sync::Arc::new(OtherDim),
            kludge_config::CoderIndexConfig::default(),
        );
        let strict = other.search("login token", 5).unwrap_err();
        assert!(strict.contains("the query has 3"), "{strict}");
        let s = other
            .search_where_or_text("login token", 5, 20, &|_| true)
            .unwrap();
        let why = s.vectors_unavailable.clone().unwrap();
        assert!(
            why.starts_with("sqlite search: `coder/index/chunks` holds ")
                && why.ends_with("the query has 3"),
            "{why}"
        );
        assert_eq!(s.hits[0].path, "auth.py", "{:?}", s.hits);
        let n = other
            .neighbourhood("login token", &crate::NeighbourhoodOpts::default())
            .unwrap();
        assert_eq!(n.vectors_unavailable.as_deref(), Some(why.as_str()));
        assert_eq!(n.hits[0].path, "auth.py");
        let none = other.search_where_or_text("zebra quokka", 5, 20, &|_| true);
        assert_eq!(none.map(|s| s.hits.len()), Err(why.clone()));
        // A table being re-embedded: its busy reason.
        db.set_busy(CHUNKS_TREE, Some("re-embedding for bge: 0/1".into()));
        assert!(ix.search("login token", 5).is_err());
        let s = ix
            .search_where_or_text("login token", 5, 20, &|_| true)
            .unwrap();
        assert_eq!(
            s.vectors_unavailable.as_deref(),
            Some("re-embedding for bge: 0/1")
        );
        assert_eq!(s.hits[0].path, "auth.py");
        let n = ix
            .neighbourhood("login", &crate::NeighbourhoodOpts::default())
            .unwrap();
        assert_eq!(
            n.vectors_unavailable.as_deref(),
            Some("re-embedding for bge: 0/1")
        );
        db.set_busy(CHUNKS_TREE, None);
        let _ = std::fs::remove_dir_all(r);
    }
}
