//! The Editor's go-to keys: what a definition-family answer does (`gd`
//! `gD` `gy`, `<leader> r d` / `r t` / `r i`), the fallback when the
//! language server has nothing (this file's declarations, then the code
//! index), `gf` (the file under the cursor), `gx` (the URL under the
//! cursor, in the OS opener) and the `g` level of the which-key sheet.
//!
//! Answers arrive in `Tab::poll` (`poll_lsp_answers`), never in
//! `render`, so a slow server's answer lands without a keypress.

use super::*;
use daily::short;
use kludge_buffer::goto::FileTarget;
use kludge_buffer::markdown::{self, Launch};
use kludge_buffer::{GotoResult, HostRequest};
use kludge_kg::Symbol;
use kludge_lsp::Goto;

/// Most rows a code-index fallback offers.
const MAX_INDEX_HITS: usize = 50;

/// The `g` chord's rows for the which-key sheet (`Buffer` owns the
/// chord; the sheet lists it). Same keys as `kludge_buffer::vim::G_KEYS`.
pub(crate) const G_TREE: &[(&str, &str)] = &[
    ("g", "first line ({n}gg: line n)"),
    ("d", "go to definition"),
    ("D", "go to declaration"),
    ("y", "go to type definition"),
    ("r", "references"),
    ("f", "open the file under the cursor"),
    ("x", "open the URL under the cursor"),
    ("u", "lowercase {motion} (guu: line)"),
    ("U", "uppercase {motion} (gUU: line)"),
    ("~", "toggle case {motion} (g~~: line)"),
    ("c", "comment {motion} (gcc: line)"),
    ("q", "reflow {motion} (gqq: line)"),
    ("v", "reselect the last selection"),
    ("i", "insert where you left off"),
    ("l", "line diagnostics"),
    (";", "older change"),
    (",", "newer change"),
    ("e", "back to a word end"),
    ("E", "back to a WORD end"),
    ("J", "join without a space"),
    ("j", "down a screen row"),
    ("k", "up a screen row"),
];

/// The which-key sheet while `g` waits for its second key.
pub(crate) fn g_sheet() -> WhichKeySheet {
    WhichKeySheet {
        level: "g".into(),
        title: "g  go to / case / more".into(),
        footer: "Esc  cancel".into(),
        entries: which_key_rows(G_TREE, &[], &[]),
        pin: false,
    }
}

impl EditorTab {
    /// Say `msg` on buffer `idx`'s modeline (where the key was typed).
    fn say(&mut self, idx: usize, msg: &str) {
        if let Some(b) = self.buffers.get_mut(idx) {
            b.set_status_info(msg);
        }
    }

    /// A go-to request ended (from `poll`): jump, open the picker, or -
    /// when the server had nothing - look in this file and the code index
    /// first (definition / declaration), then say why there is none.
    pub(crate) fn goto_answer(&mut self, from: usize, kind: Goto, word: &str, result: GotoResult) {
        let label = kind.label();
        match result {
            GotoResult::Found(locs) => {
                let items = self.location_items(&locs);
                if items.is_empty() {
                    self.say(from, &format!("{label}: the server's answer is not a file"));
                } else {
                    self.goto_items(label, items, None);
                }
            }
            GotoResult::Nothing(why) => {
                let fallback =
                    matches!(kind, Goto::Definition | Goto::Declaration) && !word.is_empty();
                if fallback && self.goto_fallback(from, label, word, &why) {
                    return;
                }
                let msg = if word.is_empty() {
                    format!("no {label} here: {why}")
                } else if fallback {
                    format!("no {label} for `{word}`: {why}; not in this file or the code index")
                } else {
                    format!("no {label} for `{word}`: {why}")
                };
                self.say(from, &msg);
            }
        }
    }

    /// One location: record the jump and go there (the status names the
    /// source when it is not the server). Several: the location picker.
    fn goto_items(&mut self, label: &str, items: Vec<PickItem>, source: Option<String>) {
        if let [only] = items.as_slice() {
            let loc = (only.path.clone(), only.line, only.col);
            if let Some(here) = self.here_loc() {
                self.jumps.push(here, same_line);
            }
            self.goto_loc(&loc);
            if let Some(b) = self.active_buffer_mut() {
                match &source {
                    Some(s) => b.set_status_info(&format!("{label} ({s})")),
                    None => b.status = None,
                }
            }
            return;
        }
        let n = items.len();
        let title = match source {
            Some(s) => format!("{label} ({s}, {n})"),
            None => format!("{label} ({n})"),
        };
        self.picker = Some(Picker::new(title, items));
    }

    /// The server had nothing: `word`'s declarations in buffer `from`'s
    /// text, else in the code index (exact names, narrowed to the
    /// project). True when it jumped or opened the picker.
    fn goto_fallback(&mut self, from: usize, label: &str, word: &str, why: &str) -> bool {
        let Some(buf) = self.buffers.get(from) else {
            return false;
        };
        let path = buf.path.clone();
        let text = buf.text();
        let root = self.current_project_root.clone();
        // 1. This file: the declaration scanner over the buffer's text.
        if let Some(lang) = kludge_kg::lang_of(&path) {
            let items: Vec<PickItem> = kludge_kg::scan("", "", &text, lang)
                .into_iter()
                .filter(|s| s.name == word)
                .map(|s| symbol_pick(&path, &text, &s, root.as_deref()))
                .collect();
            if !items.is_empty() {
                self.goto_items(label, items, Some(format!("this file; {why}")));
                return true;
            }
        }
        // 2. The code index: `kg/names` -> `kg/symbols`, a KV read.
        let Some(kv) = self.kv.clone() else {
            return false;
        };
        let under = root.as_deref().map(kludge_kg::index::canonical_root);
        let mut items = Vec::new();
        for s in kludge_kg::symbols_named(&*kv, None, word) {
            let abs = Path::new(&s.repo).join(&s.path);
            if under.as_deref().is_some_and(|r| !abs.starts_with(r)) {
                continue;
            }
            let Some(text) = self.text_of(&abs) else {
                continue;
            };
            items.push(symbol_pick(&abs, &text, &s, root.as_deref()));
            if items.len() >= MAX_INDEX_HITS {
                break;
            }
        }
        if items.is_empty() {
            return false;
        }
        self.goto_items(label, items, Some(format!("code index; {why}")));
        true
    }

    /// `gf` / `gx` from the buffer (after the key).
    pub(crate) fn host_request(&mut self, req: HostRequest) {
        match req {
            HostRequest::OpenFile(t) => self.open_file_target(&t),
            HostRequest::OpenUrl(u) => self.open_url(&u),
        }
    }

    /// `gf`: the file the name under the cursor names - absolute, `~/`,
    /// else beside the buffer's file, then under the project root, then
    /// the session's directory - at its `:line[:col]` when given.
    fn open_file_target(&mut self, t: &FileTarget) {
        let Some(idx) = self.active_buf_idx() else {
            return;
        };
        let dir = self.buffers[idx].path.parent().map(Path::to_path_buf);
        let name = match t.path.strip_prefix("~/") {
            Some(rest) => dirs::home_dir().map_or_else(|| PathBuf::from(&t.path), |h| h.join(rest)),
            None => PathBuf::from(&t.path),
        };
        let candidates: Vec<PathBuf> = if name.is_absolute() {
            vec![name]
        } else {
            [
                dir,
                self.current_project_root.clone(),
                Some(self.ctx.cwd().to_path_buf()),
            ]
            .into_iter()
            .flatten()
            .map(|d| d.join(&name))
            .collect()
        };
        let Some(found) = candidates.iter().find(|c| c.is_file()) else {
            let msg = if candidates.iter().any(|c| c.is_dir()) {
                format!("gf: {} is a directory", t.path)
            } else {
                format!(
                    "gf: no file `{}` (looked beside this file, in the project and the session's directory)",
                    t.path
                )
            };
            self.say(idx, &msg);
            return;
        };
        let found = fs::canonicalize(found).unwrap_or_else(|_| found.clone());
        if let Some(here) = self.here_loc() {
            self.jumps.push(here, same_line);
        }
        match t.line {
            Some(line) => {
                let loc = (
                    found,
                    line.saturating_sub(1),
                    t.col.unwrap_or(1).saturating_sub(1),
                );
                self.goto_loc(&loc);
            }
            None => self.open_or_focus(found),
        }
    }

    /// `gx`: the OS opener on `url`, detached, with the session's child
    /// env (a test's sandboxed `PATH` holds a fake one).
    fn open_url(&mut self, url: &str) {
        self.url_launch = Some(markdown::open_url(url, self.ctx.child_env()));
        self.set_status(format!("opening {url} ..."), StatusKind::Info);
    }

    /// The `gx` launch's report, once it came (from `poll`).
    pub(crate) fn poll_url_launch(&mut self) -> bool {
        let Some(r) = self.url_launch.as_ref().and_then(Launch::poll) else {
            return false;
        };
        self.url_launch = None;
        match r {
            Ok(m) => self.set_status(m, StatusKind::Info),
            Err(e) => self.set_status(e, StatusKind::Error),
        }
        true
    }

    /// Whether a `gx` launch is still waiting for its report (tests).
    #[cfg(test)]
    pub(crate) fn url_launch_pending(&self) -> bool {
        self.url_launch.is_some()
    }
}

/// A picker row for symbol `s` declared in `text` (the file at `path`):
/// the declaration line, the name's column on it.
fn symbol_pick(path: &Path, text: &str, s: &Symbol, root: Option<&Path>) -> PickItem {
    let row = note_links::decl_row(text, s);
    let line = text.lines().nth(row).unwrap_or("");
    let col = line.find(&s.name).map_or(0, |b| line[..b].chars().count());
    let label = if s.signature.is_empty() {
        line.trim().to_string()
    } else {
        s.signature.clone()
    };
    PickItem {
        label,
        detail: format!("{}:{}", short(path, root), row + 1),
        path: path.to_path_buf(),
        line: row,
        col,
    }
}
