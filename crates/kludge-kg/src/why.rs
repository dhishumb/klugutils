//! What the graph knows about why one symbol is the way it is (K3,
//! `docs/plans/kg-slice-3.md` section 4): the notes linking it (then its
//! file) through `notes/code_links`, the notes whose text names it
//! (`fts_notes`), and its `uses` edges both ways. The git history is the
//! caller's (`kludge kg why`, the chat's `!why`, the MCP `why` tool run
//! `git log -S` themselves): this crate starts no process.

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
        let mut notes: Vec<NoteMention> = Vec::new();
        if note_rows > 0
            && let Some(ts) = self.text()
        {
            let limit = note_rows + decisions.len();
            for t in ts.search(NOTES_TABLE, &sym.name, limit).unwrap_or_default() {
                if decisions.iter().any(|d| d.id == t.id) || notes.iter().any(|n| n.id == t.id) {
                    continue;
                }
                let title = self.note_title(&t.id).unwrap_or_else(|| t.id.clone());
                notes.push(NoteMention { id: t.id, title });
                if notes.len() >= note_rows {
                    break;
                }
            }
        }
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
}
