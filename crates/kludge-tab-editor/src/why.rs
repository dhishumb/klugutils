//! `<leader> t w` (K3): the chat's `!why` card for the symbol under the
//! cursor. The editor only names the code (`note_links::code_here`: the
//! repo, the path, the innermost symbol) and posts
//! `TabAction::RunChatCommand("!why <repo>:<path>#<qualname>")`; the
//! shell runs it on this session's chat view, which builds the card on a
//! worker.

use kludge_buffer::StatusKind;
use kludge_tab_api::TabAction;
use kludge_tab_api::code_links as api;

use crate::EditorTab;
use crate::note_links::code_here;

impl EditorTab {
    /// `<leader> t w`: `!why` on the symbol under the cursor (the file
    /// when none), in this session's chat.
    pub(crate) fn why_here(&mut self) {
        let project = self.current_project_root.clone();
        let Some(here) = self
            .active_buffer()
            .and_then(|b| code_here(b, project.as_deref()))
        else {
            self.set_status("no file here to ask why about".into(), StatusKind::Info);
            return;
        };
        let sym = here.symbol.as_ref().map_or("", |s| s.qualname.as_str());
        let target = api::link_text(&here.repo, &here.rel, sym);
        self.set_status(format!("why {target} (in the chat)"), StatusKind::Info);
        self.pending_action = Some(TabAction::RunChatCommand(format!("!why {target}")));
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    use kludge_tab_api::{SessionCtx, Tab, TabAction};

    use crate::EditorTab;

    const PY: &str = "import os\n\n\nclass UserRepo:\n    \"\"\"Users.\"\"\"\n\n    def find(self, id):\n        return id\n";

    struct Fx {
        tab: EditorTab,
        dir: PathBuf,
        _rt: tokio::runtime::Runtime,
    }

    impl Drop for Fx {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// `kludge/app/users.py` open (a git repo named `kludge`), the cursor
    /// on 1-based `line`.
    fn fx(line: usize) -> Fx {
        let base = std::env::temp_dir().join(format!("kludge-ed-why-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let repo = base.join("kludge");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("app")).unwrap();
        let file = repo.join("app/users.py");
        std::fs::write(&file, PY).unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let kv = Arc::new(kludge_storage::SqliteStore::open_in_memory().unwrap());
        let mut tab = EditorTab::new(
            Arc::new(kludge_lsp::LspManager::new(rt.handle().clone())),
            Arc::new(kludge_config::Config::default()),
            kv,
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
            dir: base,
            _rt: rt,
        }
    }

    fn keys(tab: &mut EditorTab, s: &str) {
        for c in s.chars() {
            tab.handle_event(&Event::Key(KeyEvent::new(
                KeyCode::Char(c),
                KeyModifiers::NONE,
            )));
        }
    }

    /// `<leader> t w` in a method runs `!why repo:path#qualname` in the
    /// chat; outside any symbol, the file.
    #[test]
    fn t_w_runs_why_on_the_symbol() {
        let mut f = fx(8);
        keys(&mut f.tab, " tw");
        match f.tab.take_pending_action() {
            Some(TabAction::RunChatCommand(cmd)) => {
                assert_eq!(cmd, "!why kludge:app/users.py#UserRepo.find")
            }
            other => panic!("expected RunChatCommand, got {}", other.is_some()),
        }
        if let Some(b) = f.tab.active_buffer_mut() {
            b.editor.cursor = edtui::Index2::new(0, 0);
        }
        keys(&mut f.tab, " tw");
        assert!(matches!(
            f.tab.take_pending_action(),
            Some(TabAction::RunChatCommand(cmd)) if cmd == "!why kludge:app/users.py"
        ));
    }
}
