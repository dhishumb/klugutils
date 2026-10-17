//! What the graph knows about why one symbol is the way it is (K3,
//! `docs/plans/kg-slice-3.md` section 4): the notes linking it (then its
//! file) through `notes/code_links`, the notes whose text names it
//! (`fts_notes`), and its `uses` edges both ways; [`Index::why_file`] the
//! same for a whole file (the chat's `!why <path>`). The git history is
//! the caller's (`kludge kg why`, the chat's `!why`, the MCP `why` tool
//! run `git log` themselves): this crate starts no process.

use kludge_storage::NOTES_TABLE;

use crate::code_links;
use crate::edges::{Edge, SymbolId, USES};
use crate::index::Index;
use crate::neighbourhood::NoteRef;
use crate::symbols::Symbol;

/// A note whose text names the symbol (it does not link it).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct NoteMention {
    pub id: String,
    pub title: String,
}

/// The card's data, git aside.
#[derive(Clone, Debug)]
pub struct WhyData {
    pub symbol: Symbol,
    /// Notes linking the symbol, then its file (`symbol` empty there).
    pub decisions: Vec<NoteRef>,
    /// Notes naming it in their text, the linked ones left out.
    pub notes: Vec<NoteMention>,
    /// `uses` edges arriving at the symbol, heaviest first.
    pub used_by: Vec<Edge>,
    /// `uses` edges leaving it, heaviest first.
    pub uses: Vec<Edge>,
}

/// The file card's data (the chat's `!why <path>`), history aside.
#[derive(Clone, Debug)]
pub struct WhyFileData {
    /// The canonical root.
    pub repo: String,
    /// Repo-relative.
    pub rel: String,
    pub symbols: Vec<Symbol>,
    /// Notes linking one of its symbols (in `symbols` order), then the
    /// file itself (`symbol` empty there).
    pub decisions: Vec<NoteRef>,
    /// The word the notes were searched for: the file's stem.
    pub term: String,
    /// Notes naming `term` in their text, the linked ones left out.
    pub notes: Vec<NoteMention>,
    /// `uses` edges arriving at its symbols from outside the file,
    /// heaviest first.
    pub used_by: Vec<Edge>,
    /// `uses` edges leaving its symbols, heaviest first.
    pub uses: Vec<Edge>,
}

impl Index {
    /// [`WhyData`] for `sym`: at most `note_rows` mentioning notes and
    /// `uses_cap` edges each way. Store reads only (no embed), so it may
    /// run anywhere a store read may.
    pub fn why(&self, sym: &Symbol, note_rows: usize, uses_cap: usize) -> WhyData {
        let repo = crate::neighbourhood::repo_name(&sym.repo);
        let rows = self.code_link_rows();
        let file_links = code_links::lookup(&rows, repo, &sym.path, None);
        let mut decisions: Vec<NoteRef> = Vec::new();
        for r in code_links::lookup(&rows, repo, &sym.path, Some((&sym.name, &sym.qualname))) {
            let on_file = file_links.contains(&r);
            decisions.push(NoteRef {
                id: r.id,
                title: r.title,
                line: r.line,
                repo: repo.to_string(),
                path: sym.path.clone(),
                symbol: if on_file {
                    String::new()
                } else {
                    sym.qualname.clone()
                },
            });
        }
        let notes = self.mentions(&sym.name, note_rows, &decisions);
        let id = SymbolId::of(sym);
        let mut used_by = self.edges_in(&id, USES);
        used_by.truncate(uses_cap);
        let mut uses = self.edges_out(&id, USES);
        uses.truncate(uses_cap);
        WhyData {
            symbol: sym.clone(),
            decisions,
            notes,
            used_by,
            uses,
        }
    }

    /// [`WhyFileData`] for the file `rel` of the repo at `repo_root` (its
    /// canonical root) holding `symbols`: at most `note_rows` notes
    /// naming its stem and `uses_cap` edges each way. Store reads only.
    pub fn why_file(
        &self,
        repo_root: &str,
        rel: &str,
        symbols: &[Symbol],
        note_rows: usize,
        uses_cap: usize,
    ) -> WhyFileData {
        let repo = crate::neighbourhood::repo_name(repo_root);
        let rows = self.code_link_rows();
        let file_links = code_links::lookup(&rows, repo, rel, None);
        let mut decisions: Vec<NoteRef> = Vec::new();
        let push = |r: code_links::LinkRef, symbol: &str, out: &mut Vec<NoteRef>| {
            if out.iter().any(|d| d.id == r.id && d.line == r.line) {
                return;
            }
            out.push(NoteRef {
                id: r.id,
                title: r.title,
                line: r.line,
                repo: repo.to_string(),
                path: rel.to_string(),
                symbol: symbol.to_string(),
            });
        };
        for s in symbols {
            for r in code_links::lookup(&rows, repo, rel, Some((&s.name, &s.qualname))) {
                if !file_links.contains(&r) {
                    push(r, &s.qualname, &mut decisions);
                }
            }
        }
        for r in file_links {
            push(r, "", &mut decisions);
        }
        let term = std::path::Path::new(rel)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(rel)
            .to_string();
        let notes = self.mentions(&term, note_rows, &decisions);
        let in_file = |id: &SymbolId| id.repo == repo_root && id.path == rel;
        let mut used_by: Vec<Edge> = Vec::new();
        let mut uses: Vec<Edge> = Vec::new();
        for s in symbols {
            let id = SymbolId::of(s);
            used_by.extend(
                self.edges_in(&id, USES)
                    .into_iter()
                    .filter(|e| !in_file(&e.src)),
            );
            uses.extend(self.edges_out(&id, USES));
        }
        for list in [&mut used_by, &mut uses] {
            list.sort_by(|a, b| b.w.cmp(&a.w));
            list.truncate(uses_cap);
        }
        WhyFileData {
            repo: repo_root.to_string(),
            rel: rel.to_string(),
            symbols: symbols.to_vec(),
            decisions,
            term,
            notes,
            used_by,
            uses,
        }
    }

    /// Up to `note_rows` notes whose text holds every word of `term`
    /// (`fts_notes`), the ones in `linked` left out.
    fn mentions(&self, term: &str, note_rows: usize, linked: &[NoteRef]) -> Vec<NoteMention> {
        let mut notes: Vec<NoteMention> = Vec::new();
        let Some(ts) = self.text().filter(|_| note_rows > 0) else {
            return notes;
        };
        let limit = note_rows + linked.len();
        for t in ts.search(NOTES_TABLE, term, limit).unwrap_or_default() {
            if linked.iter().any(|d| d.id == t.id) || notes.iter().any(|n| n.id == t.id) {
                continue;
            }
            let title = self.note_title(&t.id).unwrap_or_else(|| t.id.clone());
            notes.push(NoteMention { id: t.id, title });
            if notes.len() >= note_rows {
                break;
            }
        }
        notes
    }

    /// Every `notes/code_links` row (the `_gen` row left out).
    pub(crate) fn code_link_rows(&self) -> Vec<code_links::CodeLinkRow> {
        code_links::rows_from(
            self.kv
                .iter_prefix(code_links::TABLE, b"")
                .unwrap_or_default()
                .into_iter()
                .filter(|(k, _)| k.as_slice() != code_links::GEN_KEY)
                .collect(),
        )
    }

    fn note_title(&self, id: &str) -> Option<String> {
        let v = self.kv.get(NOTES_TABLE, id.as_bytes()).ok().flatten()?;
        serde_json::from_slice::<serde_json::Value>(&v)
            .ok()?
            .get("title")?
            .as_str()
            .map(str::to_string)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::neighbourhood::tests::fixture;

    #[test]
    fn why_lists_the_linking_and_naming_notes_and_the_edges() {
        let (ix, _db, api, web) = fixture();
        let root = api.display().to_string();
        let find = ix
            .symbol(Some(&root), "UserRepo.find")
            .into_iter()
            .next()
            .unwrap();
        let w = ix.why(&find, 5, 8);
        assert_eq!(w.decisions.len(), 1);
        assert_eq!(w.decisions[0].id, "n1");
        assert_eq!(w.decisions[0].symbol, "UserRepo.find");
        // `find` is named by the onboarding note; the linked one is left out.
        assert_eq!(
            w.notes,
            [NoteMention {
                id: "n3".into(),
                title: "Onboarding checklist".into()
            }]
        );
        assert_eq!(w.uses.len(), 1);
        assert_eq!(w.uses[0].dst.qualname, "load_row");
        assert!(w.used_by.is_empty());
        let load = ix
            .symbol(Some(&root), "load_row")
            .into_iter()
            .next()
            .unwrap();
        let w = ix.why(&load, 5, 8);
        assert_eq!(w.used_by[0].src.qualname, "UserRepo.find");
        assert!(w.decisions.is_empty());
        let _ = (std::fs::remove_dir_all(api), std::fs::remove_dir_all(web));
    }

    /// The file card: the links on its symbols then on the file, the
    /// notes naming its stem (the linked left out), the edges arriving
    /// from outside the file (an in-file call is not one) and leaving it.
    #[test]
    fn why_file_lists_the_links_the_naming_notes_and_the_outside_edges() {
        use crate::index::test_support::repo;
        use kludge_storage::KvStore;

        let (ix, db, api, web) = fixture();
        let root = api.display().to_string();
        let name = api.file_name().unwrap().to_str().unwrap().to_string();
        KvStore::put_many(
            db.as_ref(),
            code_links::TABLE,
            &[(
                code_links::key(&name, "app/users.py", ""),
                code_links::encode_refs(&[code_links::LinkRef {
                    id: "n2".into(),
                    title: "Decision: client retries".into(),
                    line: 2,
                }]),
            )],
        )
        .unwrap();
        let syms = ix.symbols_in(&root, "app/users.py");
        let w = ix.why_file(&root, "app/users.py", &syms, 5, 8);
        assert_eq!(w.term, "users");
        let ds: Vec<(&str, &str)> = w
            .decisions
            .iter()
            .map(|d| (d.id.as_str(), d.symbol.as_str()))
            .collect();
        assert_eq!(ds, [("n1", "UserRepo.find"), ("n2", "")]);
        assert!(
            w.decisions
                .iter()
                .all(|d| d.path == "app/users.py" && d.repo == name)
        );
        // "Read the users module." names the stem; the linked n1 is left out.
        assert_eq!(
            w.notes,
            [NoteMention {
                id: "n3".into(),
                title: "Onboarding checklist".into()
            }]
        );
        assert_eq!(w.uses.len(), 1, "{:?}", w.uses);
        assert_eq!(w.uses[0].dst.path, "app/db.py");
        assert!(w.used_by.is_empty(), "{:?}", w.used_by);
        let db_syms = ix.symbols_in(&root, "app/db.py");
        let d = ix.why_file(&root, "app/db.py", &db_syms, 5, 8);
        assert_eq!(d.used_by.len(), 1, "{:?}", d.used_by);
        assert_eq!(d.used_by[0].src.qualname, "UserRepo.find");
        assert!(d.decisions.is_empty() && d.uses.is_empty());

        // An in-file caller is not `used by`; a caller in another file is.
        let r = repo(
            "why-file-edges",
            &[
                (
                    "pipe.py",
                    "def normalize_value(x):\n    return x\n\n\ndef run_pipeline(y):\n    return normalize_value(y)\n",
                ),
                (
                    "main.py",
                    "def entry_point():\n    return run_pipeline(1)\n",
                ),
            ],
        );
        ix.index_repo(&r).unwrap();
        let r = crate::index::canonical_root(&r);
        let rs = r.display().to_string();
        let syms = ix.symbols_in(&rs, "pipe.py");
        let p = ix.why_file(&rs, "pipe.py", &syms, 5, 8);
        let srcs: Vec<&str> = p.used_by.iter().map(|e| e.src.qualname.as_str()).collect();
        assert_eq!(srcs, ["entry_point"]);
        assert!(
            p.uses
                .iter()
                .any(|e| e.src.qualname == "run_pipeline" && e.dst.qualname == "normalize_value"),
            "{:?}",
            p.uses
        );
        let _ = (
            std::fs::remove_dir_all(api),
            std::fs::remove_dir_all(web),
            std::fs::remove_dir_all(r),
        );
    }
}
