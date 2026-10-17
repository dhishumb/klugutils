//! Notes about the code under the cursor (K2): `<leader> t d` starts a
//! decision note for the enclosing symbol, `<leader> t n` lists the notes
//! linking it (or its file), and `[editor] note_links` puts `N notes`,
//! dim, at the end of a linked definition line.
//!
//! The Notes tab owns the notes; this side only reads the
//! `notes/code_links` KV table it writes (`kludge_tab_api::code_links`)
//! and posts `TabAction::OpenTabAt { "Notes", .. }` - no tab crate
//! depends on another. The table is polled by its `_gen` row once a
//! second from `Tab::poll`, re-read whole only when that moved; the
//! end-of-line note is computed per buffer on open and after a rebuild -
//! never per keystroke or per render.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use kludge_buffer::{Buffer, StatusKind};
use kludge_kg::{Symbol, lang_of, scan};
use kludge_tab_api::TabAction;
use kludge_tab_api::code_links::{self as api, CodeLinkRow, LinkRef};

use crate::EditorTab;
use crate::lsp_ui::{PickItem, Picker};

/// How often `poll` looks at the table's generation.
const CHECK_EVERY: Duration = Duration::from_secs(1);

/// The tab's view of `notes/code_links`.
#[derive(Default)]
pub(crate) struct NoteLinks {
    /// The table, as last read.
    rows: Vec<CodeLinkRow>,
    /// Its `_gen` when read (`None`: never read).
    generation: Option<u64>,
    /// When `poll` last looked.
    checked: Option<Instant>,
    /// Per buffer path: the generation its end-of-line note was set for.
    applied: HashMap<PathBuf, u64>,
    /// Line blame owned the end-of-line slot at the last poll.
    blame_seen: bool,
    /// `[editor] note_links`.
    pub(crate) eol: bool,
    /// The picker in front lists notes: each item's `path` is a Notes
    /// target (`note:<id>:<line>`), not a file.
    pub(crate) picking: bool,
}

impl NoteLinks {
    /// Nothing read yet; `eol` is `[editor] note_links`.
    pub(crate) fn new(eol: bool) -> Self {
        Self {
            eol,
            ..Self::default()
        }
    }
}

/// Where the cursor is, in link terms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CodeHere {
    /// The repo's name (its root's last segment); empty: none found.
    pub repo: String,
    /// `/`-separated, relative to the repo root (absolute without one).
    pub rel: String,
    /// The innermost symbol around the cursor (depth 2 first, then 1).
    pub symbol: Option<Symbol>,
}

/// The repo root of `file`: `project` when the file is under it, else the
/// nearest ancestor holding `.git`.
pub(crate) fn repo_root(file: &Path, project: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = project
        && file.starts_with(p)
    {
        return Some(p.to_path_buf());
    }
    file.ancestors()
        .skip(1)
        .find(|d| d.join(".git").exists())
        .map(Path::to_path_buf)
}

/// The symbol whose lines hold `line` (1-based): a depth-2 one first
/// (a method), then depth 1.
pub(crate) fn enclosing(symbols: &[Symbol], line: u32) -> Option<Symbol> {
    let hit = |d: u8| {
        symbols
            .iter()
            .filter(|s| s.depth == d && s.start <= line && line <= s.end)
            .min_by_key(|s| s.end - s.start)
            .cloned()
    };
    hit(2).or_else(|| hit(1))
}

/// The 0-based row a symbol's declaration is on: the first of its lines
/// naming it (its `start` counts doc lines and decorators).
pub(crate) fn decl_row(text: &str, s: &Symbol) -> usize {
    let first = s.start.saturating_sub(1) as usize;
    text.lines()
        .enumerate()
        .skip(first)
        .take((s.end.saturating_sub(s.start) + 1) as usize)
        .find(|(_, l)| l.contains(&s.name))
        .map_or(first, |(i, _)| i)
}

/// The code under the cursor of `buf`: its repo, path and symbol.
pub(crate) fn code_here(buf: &Buffer, project: Option<&Path>) -> Option<CodeHere> {
    let (repo, rel) = repo_rel(buf, project)?;
    let symbol = lang_of(&buf.path).and_then(|lang| {
        let syms = scan(&repo, &rel, &buf.text(), lang);
        enclosing(&syms, buf.editor.cursor.row as u32 + 1)
    });
    Some(CodeHere { repo, rel, symbol })
}

/// `(repo name, repo-relative path)` of `buf`'s file; `None` for a
/// scratch buffer.
fn repo_rel(buf: &Buffer, project: Option<&Path>) -> Option<(String, String)> {
    if buf.is_scratch() || buf.path.as_os_str().is_empty() {
        return None;
    }
    let path = &buf.path;
    Some(match repo_root(path, project) {
        Some(root) => (
            root.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            path.strip_prefix(&root)
                .unwrap_or(path)
                .to_string_lossy()
                .replace('\\', "/"),
        ),
        None => (String::new(), path.to_string_lossy().replace('\\', "/")),
    })
}

/// The end-of-line notes for `text` (the file `rel` in `repo`): `N notes`
/// on the declaration row of every linked symbol (K3: one per definition,
/// was the first only), and the file's own links on row 0 (`N notes on
/// this file`, or `, M on this file` after a definition's note there).
pub(crate) fn eol_note(
    rows: &[CodeLinkRow],
    repo: &str,
    rel: &str,
    symbols: &[Symbol],
    text: &str,
) -> Vec<(usize, String)> {
    let plural = |n: usize| {
        if n == 1 {
            "1 note".to_string()
        } else {
            format!("{n} notes")
        }
    };
    // Symbol links only: the file's own links are counted at row 0.
    let file_only = api::lookup(rows, repo, rel, None);
    let mut linked: Vec<(usize, usize)> = Vec::new();
    for s in symbols {
        let refs = api::lookup(rows, repo, rel, Some((&s.name, &s.qualname)));
        let n = refs.iter().filter(|r| !file_only.contains(r)).count();
        if n > 0 {
            linked.push((decl_row(text, s), n));
        }
    }
    linked.sort();
    linked.dedup_by_key(|(r, _)| *r);
    let mut out: Vec<(usize, String)> = linked
        .iter()
        .map(|(row, n)| (*row, format!("{}  <leader> t n", plural(*n))))
        .collect();
    if !file_only.is_empty() {
        let n = file_only.len();
        match out.first_mut().filter(|(r, _)| *r == 0) {
            Some((_, t)) => {
                *t = t.replacen("  <leader>", &format!(", {n} on this file  <leader>"), 1)
            }
            None => out.insert(0, (0, format!("{} on this file  <leader> t n", plural(n)))),
        }
    }
    out
}

impl EditorTab {
    /// `<leader> t d`: a decision note for the symbol under the cursor
    /// (the file when none), in the Notes tab.
    pub(crate) fn decision_here(&mut self) {
        let project = self.current_project_root.clone();
        let Some(here) = self
            .active_buffer()
            .and_then(|b| code_here(b, project.as_deref()))
        else {
            self.set_status(
                "no file here to write a decision about".into(),
                StatusKind::Info,
            );
            return;
        };
        let sym = here.symbol.as_ref().map_or("", |s| s.qualname.as_str());
        self.set_status(
            format!(
                "decision note: {}",
                api::link_text(&here.repo, &here.rel, sym)
            ),
            StatusKind::Info,
        );
        self.pending_action = Some(TabAction::OpenTabAt {
            name: "Notes".into(),
            target: api::decision_target(&here.repo, &here.rel, sym),
        });
    }

    /// `<leader> t n`: the notes linking the symbol under the cursor, then
    /// its file, in the picker; `Enter` opens one in the Notes tab.
    pub(crate) fn notes_here(&mut self) {
        let project = self.current_project_root.clone();
        let Some(here) = self
            .active_buffer()
            .and_then(|b| code_here(b, project.as_deref()))
        else {
            self.set_status("no file here".into(), StatusKind::Info);
            return;
        };
        self.reload_note_links();
        let sym = here
            .symbol
            .as_ref()
            .map(|s| (s.name.as_str(), s.qualname.as_str()));
        let refs = api::lookup(&self.notes.rows, &here.repo, &here.rel, sym);
        if refs.is_empty() {
            self.set_status(
                "no notes link here (<leader> t d writes one)".into(),
                StatusKind::Info,
            );
            return;
        }
        let what = here
            .symbol
            .as_ref()
            .map_or_else(|| here.rel.clone(), |s| s.qualname.clone());
        self.picker = Some(Picker::new(
            format!("notes linking {what}"),
            refs.iter().map(note_item).collect(),
        ));
        self.notes.picking = true;
    }

    /// The table read now (and its generation).
    fn reload_note_links(&mut self) {
        let Some(kv) = self.kv.clone() else { return };
        let generation =
            api::decode_gen(kv.get(api::TABLE, api::GEN_KEY).ok().flatten().as_deref());
        if self.notes.generation == Some(generation) {
            return;
        }
        self.notes.rows = api::rows_from(kv.iter(api::TABLE, 0, usize::MAX).unwrap_or_default());
        self.notes.generation = Some(generation);
        self.notes.applied.clear();
    }

    /// From `Tab::poll`: once a second, follow the table's generation;
    /// with `[editor] note_links`, give each buffer not yet noted for it
    /// its end-of-line note (line blame owns the slot while it is on).
    /// True when a note changed.
    pub(crate) fn poll_note_links(&mut self) -> bool {
        if !self.notes.eol {
            return false;
        }
        if self.git.blame_eol {
            self.notes.blame_seen = true;
            return false;
        }
        if std::mem::take(&mut self.notes.blame_seen) {
            // Blame turned off cleared every note: put them back.
            self.notes.applied.clear();
        }
        let due = self
            .notes
            .checked
            .is_none_or(|t| t.elapsed() >= CHECK_EVERY);
        if due {
            self.notes.checked = Some(Instant::now());
            self.reload_note_links();
        }
        let Some(generation) = self.notes.generation else {
            return false;
        };
        let project = self.current_project_root.clone();
        let mut changed = false;
        for i in 0..self.buffers.len() {
            let path = self.buffers[i].path.clone();
            if self.notes.applied.get(&path) == Some(&generation) {
                continue;
            }
            self.notes.applied.insert(path, generation);
            let buf = &self.buffers[i];
            let notes = repo_rel(buf, project.as_deref())
                .map(|(repo, rel)| {
                    let text = buf.text();
                    let syms = lang_of(&buf.path)
                        .map(|l| scan(&repo, &rel, &text, l))
                        .unwrap_or_default();
                    eol_note(&self.notes.rows, &repo, &rel, &syms, &text)
                })
                .unwrap_or_default();
            self.buffers[i].set_eol_notes(notes);
            changed = true;
        }
        changed
    }

    /// `[editor] note_links` changed: notes on, or every one cleared.
    pub(crate) fn set_note_links(&mut self, on: bool) {
        if self.notes.eol == on {
            return;
        }
        self.notes.eol = on;
        self.notes.applied.clear();
        if !on && !self.git.blame_eol {
            for b in self.buffers.iter_mut() {
                b.set_eol_note(None);
            }
        }
    }

    /// A pick from the notes picker: the Notes tab at that note's line.
    pub(crate) fn open_note_pick(&mut self, it: &PickItem) {
        self.pending_action = Some(TabAction::OpenTabAt {
            name: "Notes".into(),
            target: it.path.to_string_lossy().into_owned(),
        });
    }
}

/// A picker row for one linking note: `title  (line n)`; the item's
/// `path` carries the Notes target.
fn note_item(r: &LinkRef) -> PickItem {
    PickItem {
        label: r.title.clone(),
        detail: format!("(line {})", r.line),
        path: PathBuf::from(api::note_target(&r.id, r.line)),
        line: 0,
        col: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PY: &str = "import os\n\n\nclass UserRepo:\n    \"\"\"Users.\"\"\"\n\n    def find(self, id):\n        return id\n\n    def save(self, u):\n        pass\n\n\ndef helper():\n    return 1\n";

    fn syms() -> Vec<Symbol> {
        scan("kludge", "app/users.py", PY, kludge_kg::Lang::Python)
    }

    #[test]
    fn the_enclosing_symbol_prefers_the_method() {
        let s = syms();
        // Row 7 (1-based) is `return id`, inside `find`.
        assert_eq!(enclosing(&s, 8).unwrap().qualname, "UserRepo.find");
        assert_eq!(enclosing(&s, 4).unwrap().qualname, "UserRepo");
        assert_eq!(enclosing(&s, 15).unwrap().qualname, "helper");
        assert_eq!(enclosing(&s, 1), None);
        let find = enclosing(&s, 8).unwrap();
        assert_eq!(decl_row(PY, &find), 6);
    }

    #[test]
    fn the_eol_note_counts_symbol_and_file_links() {
        let r = |id: &str, line| LinkRef {
            id: id.into(),
            title: id.into(),
            line,
        };
        let rows = vec![
            CodeLinkRow {
                repo: "kludge".into(),
                path: "app/users.py".into(),
                symbol: "UserRepo.find".into(),
                refs: vec![r("a", 1), r("b", 4)],
            },
            CodeLinkRow {
                repo: String::new(),
                path: "users.py".into(),
                symbol: "helper".into(),
                refs: vec![r("c", 2)],
            },
        ];
        let note = eol_note(&rows, "kludge", "app/users.py", &syms(), PY);
        assert_eq!(
            note,
            vec![
                (6, "2 notes  <leader> t n".to_string()),
                (13, "1 note  <leader> t n".to_string())
            ]
        );
        let file_rows = vec![CodeLinkRow {
            repo: String::new(),
            path: "app/users.py".into(),
            symbol: String::new(),
            refs: vec![r("f", 1)],
        }];
        assert_eq!(
            eol_note(&file_rows, "kludge", "app/users.py", &syms(), PY),
            vec![(0, "1 note on this file  <leader> t n".to_string())]
        );
        assert!(eol_note(&[], "kludge", "app/users.py", &syms(), PY).is_empty());
    }

    // -- through the tab -------------------------------------------------

    use std::sync::Arc;

    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    use kludge_storage::KvStore;
    use kludge_tab_api::{SessionCtx, Tab};

    struct Fx {
        tab: EditorTab,
        kv: Arc<kludge_storage::SqliteStore>,
        dir: PathBuf,
        _rt: tokio::runtime::Runtime,
    }

    impl Drop for Fx {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// A tab over an in-memory store, `kludge/app/users.py` open (a git
    /// repo named `kludge`), the cursor on 1-based `line`.
    fn fx(name: &str, note_links: bool, line: usize) -> Fx {
        let base = std::env::temp_dir().join(format!("kludge-ed-nl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let repo = base.join("kludge");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("app")).unwrap();
        let file = repo.join("app/users.py");
        std::fs::write(&file, PY).unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let kv = Arc::new(kludge_storage::SqliteStore::open_in_memory().unwrap());
        let mut config = kludge_config::Config::default();
        config.editor.note_links = note_links;
        let mut tab = EditorTab::new(
            Arc::new(kludge_lsp::LspManager::new(rt.handle().clone())),
            Arc::new(config),
            kv.clone(),
            None,
            SessionCtx::new(base.clone(), "sh".into()),
            kludge_buffer::new_shared_docs(),
        );
        tab.open_path(&file);
        if let Some(b) = tab.active_buffer_mut() {
            b.editor.cursor = edtui::Index2::new(line - 1, 4);
        }
        Fx {
            tab,
            kv,
            dir: base,
            _rt: rt,
        }
    }

    fn keys(tab: &mut EditorTab, s: &str) {
        for c in s.chars() {
            let code = match c {
                '\n' => KeyCode::Enter,
                c => KeyCode::Char(c),
            };
            tab.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
        }
    }

    fn put_rows(kv: &dyn KvStore, rows: &[CodeLinkRow], generation: u64) {
        let mut pairs: Vec<(Vec<u8>, Vec<u8>)> = rows
            .iter()
            .map(|r| {
                (
                    api::key(&r.repo, &r.path, &r.symbol),
                    api::encode_refs(&r.refs),
                )
            })
            .collect();
        pairs.push((api::GEN_KEY.to_vec(), generation.to_string().into_bytes()));
        kv.clear(api::TABLE).unwrap();
        kv.put_many(api::TABLE, &pairs).unwrap();
    }

    fn rows() -> Vec<CodeLinkRow> {
        vec![
            CodeLinkRow {
                repo: "kludge".into(),
                path: "app/users.py".into(),
                symbol: "UserRepo.find".into(),
                refs: vec![
                    LinkRef {
                        id: "n1".into(),
                        title: "Decision: find by id".into(),
                        line: 3,
                    },
                    LinkRef {
                        id: "n2".into(),
                        title: "Lookup notes".into(),
                        line: 7,
                    },
                ],
            },
            CodeLinkRow {
                repo: String::new(),
                path: "users.py".into(),
                symbol: String::new(),
                refs: vec![LinkRef {
                    id: "n3".into(),
                    title: "The users module".into(),
                    line: 1,
                }],
            },
        ]
    }

    fn screen(tab: &mut EditorTab) -> String {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        term.draw(|f| tab.render(f, f.area())).unwrap();
        let buf = term.backend().buffer().clone();
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }

    /// `<leader> t d` with the cursor in a method: the Notes tab is asked
    /// for a decision note on `UserRepo.find` in repo `kludge`.
    #[test]
    fn t_d_asks_the_notes_tab_for_a_decision_on_the_method() {
        let mut f = fx("td", false, 8);
        keys(&mut f.tab, " td");
        match f.tab.take_pending_action() {
            Some(TabAction::OpenTabAt { name, target }) => {
                assert_eq!(name, "Notes");
                assert_eq!(target, "new:decision:kludge:app/users.py#UserRepo.find");
            }
            other => panic!("expected OpenTabAt, got {}", other.is_some()),
        }
        // Outside any symbol: the file.
        if let Some(b) = f.tab.active_buffer_mut() {
            b.editor.cursor = edtui::Index2::new(0, 0);
        }
        keys(&mut f.tab, " td");
        assert!(matches!(
            f.tab.take_pending_action(),
            Some(TabAction::OpenTabAt { target, .. }) if target == "new:decision:kludge:app/users.py#"
        ));
    }

    /// `<leader> t n`: the symbol's notes then the file's, in the picker;
    /// `Enter` opens the Notes tab at the note's line; none -> a hint.
    #[test]
    fn t_n_lists_the_linking_notes_and_enter_opens_one() {
        let mut f = fx("tn", false, 8);
        keys(&mut f.tab, " tn");
        assert_eq!(
            f.tab.status.as_ref().map(|s| s.0.clone()).as_deref(),
            Some("no notes link here (<leader> t d writes one)")
        );
        put_rows(f.kv.as_ref(), &rows(), 1);
        keys(&mut f.tab, " tn");
        let p = f.tab.picker.as_ref().expect("the picker");
        let labels: Vec<String> = p
            .items
            .iter()
            .map(|i| format!("{}  {}", i.label, i.detail))
            .collect();
        assert_eq!(
            labels,
            vec![
                "Decision: find by id  (line 3)",
                "Lookup notes  (line 7)",
                "The users module  (line 1)"
            ]
        );
        let s = screen(&mut f.tab);
        assert!(s.contains("notes linking UserRepo.find"), "{s}");
        // Down, Enter: the second.
        f.tab.handle_event(&Event::Key(KeyEvent::new(
            KeyCode::Down,
            KeyModifiers::NONE,
        )));
        keys(&mut f.tab, "\n");
        assert!(f.tab.picker.is_none());
        match f.tab.take_pending_action() {
            Some(TabAction::OpenTabAt { name, target }) => {
                assert_eq!(name, "Notes");
                assert_eq!(target, "note:n2:7");
            }
            other => panic!("expected OpenTabAt, got {}", other.is_some()),
        }
        assert!(!f.tab.notes.picking);
    }

    /// `[editor] note_links`: on, `2 notes` after `find`'s line, set from
    /// the table's generation in `poll`; a rebuild moves it; off clears it.
    #[test]
    fn the_end_of_line_note_follows_the_table() {
        let mut off = fx("eol-off", false, 1);
        put_rows(off.kv.as_ref(), &rows(), 1);
        off.tab.poll();
        assert!(!screen(&mut off.tab).contains("notes"), "off by default");

        let mut f = fx("eol", true, 1);
        put_rows(f.kv.as_ref(), &rows(), 1);
        f.tab.poll();
        let s = screen(&mut f.tab);
        let line = s.lines().find(|l| l.contains("def find")).unwrap_or("");
        assert!(line.contains("2 notes  <leader> t n"), "{s}");
        // Nothing moved: the next poll writes nothing.
        f.tab.notes.checked = None;
        assert!(!f.tab.poll_note_links());
        // A rebuild without `find`'s row: the file's note on row 0.
        put_rows(f.kv.as_ref(), &rows()[1..], 2);
        f.tab.notes.checked = None;
        assert!(f.tab.poll_note_links());
        let s = screen(&mut f.tab);
        let first = s.lines().find(|l| l.contains("import os")).unwrap_or("");
        assert!(first.contains("1 note on this file"), "{s}");
        // Off: cleared.
        f.tab
            .config_changed(&Arc::new(kludge_config::Config::default()));
        assert!(!screen(&mut f.tab).contains("on this file"));
    }

    /// K3 6a: two linked methods in one buffer get a marker each; line
    /// blame owns the slot while it is on, and the notes come back after.
    #[test]
    fn two_linked_methods_get_two_markers_and_blame_wins() {
        let mut f = fx("eol-two", true, 1);
        let link = |sym: &str, id: &str| CodeLinkRow {
            repo: "kludge".into(),
            path: "app/users.py".into(),
            symbol: sym.into(),
            refs: vec![LinkRef {
                id: id.into(),
                title: id.into(),
                line: 1,
            }],
        };
        put_rows(
            f.kv.as_ref(),
            &[link("UserRepo.find", "a"), link("UserRepo.save", "b")],
            1,
        );
        f.tab.poll();
        let s = screen(&mut f.tab);
        let row = |s: &str, what: &str| {
            s.lines()
                .find(|l| l.contains(what))
                .unwrap_or("")
                .to_string()
        };
        assert!(row(&s, "def find").contains("1 note  <leader> t n"), "{s}");
        assert!(row(&s, "def save").contains("1 note  <leader> t n"), "{s}");
        // Blame on: its answer takes the slot and the notes stay away.
        keys(&mut f.tab, " gl");
        assert!(f.tab.git.blame_eol);
        if let Some(b) = f.tab.active_buffer_mut() {
            b.set_eol_note(Some((6, "Ada  2026-01-01  blame  0123abcd".into())));
        }
        f.tab.notes.checked = None;
        assert!(!f.tab.poll_note_links());
        let s = screen(&mut f.tab);
        assert!(row(&s, "def find").contains("Ada  2026-01-01"), "{s}");
        assert!(!s.contains("1 note"), "{s}");
        // Blame off: both markers back.
        keys(&mut f.tab, " gl");
        f.tab.notes.checked = None;
        assert!(f.tab.poll_note_links());
        let s = screen(&mut f.tab);
        assert!(row(&s, "def find").contains("1 note"), "{s}");
        assert!(row(&s, "def save").contains("1 note"), "{s}");
    }

    #[test]
    fn the_repo_root_is_the_project_or_the_nearest_git() {
        let base = std::env::temp_dir().join(format!("kludge-ed-notes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let repo = base.join("web");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("src")).unwrap();
        let f = repo.join("src/a.ts");
        assert_eq!(repo_root(&f, None), Some(repo.clone()));
        assert_eq!(repo_root(&f, Some(&base)), Some(base.clone()));
        assert_eq!(repo_root(Path::new("/nowhere/x.rs"), None), None);
        let _ = std::fs::remove_dir_all(&base);
    }
}
