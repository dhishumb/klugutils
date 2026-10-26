//! Source-scan key guards: no tab binds a bare `Space`, and nothing
//! binds a capital letter kludge invented.
//!
//! `Space` is the global `<leader>` (`kludge_tab_api::leader`) in every
//! tab. A tab that also bound it would toggle on the replayed leader of
//! every non-chord key - the mess the uniform-leader change removed. So
//! this reads every line of `crates/*/src` and fails on a `Char(' ')`
//! used as a key *pattern*: before a `=>`, in a `matches!(..)`, an
//! `if let .. =` or an `==` comparison. A `Char(' ')` built as a value
//! (a test pressing Space, the keymap parser's `"space" =>
//! KeyCode::Char(' ')`) is not a binding.
//!
//! Skipped: comment lines, this file's own test fixtures, and
//! `kludge-buffer` (the vim buffer, where
//! Space is a motion and `f<Space>` finds a space). `vendor/` (edtui) is
//! outside `crates/`. The leader itself compares against its configured
//! key (`KeyCode::Char(self.key)`), never the literal.
//!
//! `no_capital_bindings` is the same scan for a shifted letter: a
//! `Char('A'..='Z')` (or a capital inside `Char('p' | 'P')`) used as a
//! key pattern fails, except `G` (last row, every list), a capital whose
//! lowercase is on the same pattern (`y | Y`), and the [`CAPITAL_ALLOW`]
//! entries - vim's vocabulary in a viewer, and the invented capitals
//! `docs/plans/no-capital-keybinds.md` still owes a remap.

use std::path::{Path, PathBuf};

/// Crates whose Space is text or a motion, not a binding.
const SKIP_CRATES: &[&str] = &["kludge-buffer"];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// Whether the `Char(..)` at byte `at` of `line` is a key pattern: before
/// a `=>`, in a `matches!(..)`, an `if let .. =` or an `==` comparison.
fn used_as_pattern(line: &str, at: usize) -> bool {
    let (before, after) = line.split_at(at);
    after.contains("=>")
        || before.contains("matches!(")
        || (before.contains("if let") && after.contains(" = "))
        || before.contains("==")
        || after.contains("==")
}

/// Whether `line` uses `Char(' ')` as a key pattern.
fn binds_space(line: &str) -> bool {
    let t = line.trim_start();
    if t.starts_with("//") {
        return false;
    }
    let Some(at) = line.find("Char(' ')") else {
        return false;
    };
    used_as_pattern(line, at)
}

/// Each `Char(..)` on `line`: its byte offset and what is inside the
/// parentheses (nested ones included: `Char(c @ ('=' | '-'))`).
fn char_groups(line: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = line[from..].find("Char(") {
        let at = from + i;
        let start = at + "Char(".len();
        let mut depth = 1;
        let mut end = line.len();
        for (j, ch) in line[start..].char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = start + j;
                        break;
                    }
                }
                _ => {}
            }
        }
        out.push((at, &line[start..end]));
        from = start;
    }
    out
}

/// The single-letter char literals in `inner` (`'P'` of `'p' | 'P'`).
fn letters(inner: &str) -> impl Iterator<Item = char> + '_ {
    let b = inner.as_bytes();
    (0..b.len().saturating_sub(2))
        .filter(move |&i| b[i] == b'\'' && b[i + 2] == b'\'' && b[i + 1].is_ascii_alphabetic())
        .map(move |i| b[i + 1] as char)
}

/// Every capital letter `line` binds as a key pattern, less the
/// exemptions (`G`; an alias whose lowercase is on the same pattern).
/// `prev` / `next` are the neighbouring lines: a pattern split over
/// lines (`| KeyCode::Char('Y')`) is a binding, and its lowercase may sit
/// on the line next to it.
fn bound_capitals(line: &str, prev: &str, next: &str) -> Vec<char> {
    if line.trim_start().starts_with("//") {
        return Vec::new();
    }
    let t = line.trim();
    let continued = t.starts_with('|') || t.ends_with('|') || next.trim_start().starts_with('|');
    let window: Vec<&str> = if continued {
        vec![prev, line, next]
    } else {
        vec![line]
    };
    let lower: Vec<char> = window
        .iter()
        .flat_map(|l| char_groups(l))
        .flat_map(|(_, inner)| letters(inner))
        .filter(char::is_ascii_lowercase)
        .collect();
    let mut out = Vec::new();
    for (at, inner) in char_groups(line) {
        if !(continued || used_as_pattern(line, at)) {
            continue;
        }
        for c in letters(inner).filter(char::is_ascii_uppercase) {
            if c != 'G' && !lower.contains(&c.to_ascii_lowercase()) && !out.contains(&c) {
                out.push(c);
            }
        }
    }
    out
}

/// Every scanned source file, sorted: `crates/*/src` outside
/// [`SKIP_CRATES`] and this file (its fixtures are bindings on purpose).
fn scanned_files(crates: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for e in std::fs::read_dir(crates).expect("crates/ dir").flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if SKIP_CRATES.contains(&name.as_str()) {
            continue;
        }
        rust_files(&e.path().join("src"), &mut files);
    }
    files.retain(|p| !p.ends_with("kludge-core/src/key_scan.rs"));
    files.sort();
    files
}

/// Every `file:line: text` that binds a bare Space.
fn offenders(crates: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for p in scanned_files(crates) {
        let text = std::fs::read_to_string(&p).unwrap_or_default();
        for (i, line) in text.lines().enumerate() {
            if binds_space(line) {
                out.push(format!("{}:{}: {}", p.display(), i + 1, line.trim()));
            }
        }
    }
    out
}

/// A file's path from `crates/`, `/`-separated (`kludge-tab-git/src/lib.rs`).
fn crate_relative(crates: &Path, p: &Path) -> String {
    let rel = p.strip_prefix(crates).unwrap_or(p);
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// Every `file:line: text` that binds a capital letter outside
/// [`CAPITAL_ALLOW`]. Each entry excuses one line: two identical lines in
/// one file need two entries, so a copy of an excused line still fails.
fn capital_offenders(crates: &Path) -> Vec<String> {
    let mut left: Vec<(&str, &str)> = CAPITAL_ALLOW.iter().map(|(f, t, _)| (*f, *t)).collect();
    let mut out = Vec::new();
    for p in scanned_files(crates) {
        let rel = crate_relative(crates, &p);
        let text = std::fs::read_to_string(&p).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            let prev = if i > 0 { lines[i - 1] } else { "" };
            let next = lines.get(i + 1).copied().unwrap_or("");
            if bound_capitals(line, prev, next).is_empty() {
                continue;
            }
            let t = line.trim();
            if let Some(k) = left.iter().position(|(f, l)| *f == rel && *l == t) {
                left.swap_remove(k);
                continue;
            }
            out.push(format!("{}:{}: {}", p.display(), i + 1, t));
        }
    }
    out
}

/// The capitals still bound on purpose: `(crate-relative file, the line's
/// exact trimmed text, why)`. `why` is `"vim"` - vim's vocabulary in a
/// viewer, which stays - or `"pending"` - a capital kludge invented, which
/// a later pass of `docs/plans/no-capital-keybinds.md` remaps (and then
/// deletes the entry). One entry per line, so the list only shrinks:
/// `every_capital_allow_entry_still_matches_a_line`.
const CAPITAL_ALLOW: &[(&str, &str, &str)] = &[
    // kludge-core
    (
        "kludge-core/src/process_view.rs",
        "KeyCode::Char('K') => {",
        "pending",
    ),
    (
        "kludge-core/src/session_switch.rs",
        "KeyCode::Char('R') => self.wants_list = true,",
        "pending",
    ),
    // kludge-tab-api
    // V: a line range (visual line)
    (
        "kludge-tab-api/src/profile_grid.rs",
        "KeyCode::Char('V') => {",
        "vim",
    ),
    (
        "kludge-tab-api/src/profile_grid.rs",
        "KeyCode::Char('S') => self.toggle_secret(),",
        "pending",
    ),
    (
        "kludge-tab-api/src/profile_grid.rs",
        "KeyCode::Char('I' | 'E' | 'n' | 'C' | 'D') if self.only.is_some() => {",
        "pending",
    ),
    (
        "kludge-tab-api/src/profile_grid.rs",
        "KeyCode::Char('I') => {",
        "pending",
    ),
    (
        "kludge-tab-api/src/profile_grid.rs",
        "KeyCode::Char('E') => {",
        "pending",
    ),
    (
        "kludge-tab-api/src/profile_grid.rs",
        "KeyCode::Char('C') => {",
        "pending",
    ),
    (
        "kludge-tab-api/src/profile_grid.rs",
        "KeyCode::Char('D') => {",
        "pending",
    ),
    // kludge-tab-cloud
    (
        "kludge-tab-cloud/src/lib.rs",
        "KeyCode::Char('A') if focus == Focus::Middle && v == ViewId::Valkey => {",
        "pending",
    ),
    (
        "kludge-tab-cloud/src/lib.rs",
        "KeyCode::Char('R') => {",
        "pending",
    ),
    (
        "kludge-tab-cloud/src/lib.rs",
        "KeyCode::Char('D') => {",
        "pending",
    ),
    (
        "kludge-tab-cloud/src/lib.rs",
        "KeyCode::Char('P') => {",
        "pending",
    ),
    (
        "kludge-tab-cloud/src/lib.rs",
        "KeyCode::Char('Q') => {",
        "pending",
    ),
    // kludge-tab-db
    (
        "kludge-tab-db/src/lib.rs",
        "KeyCode::Char('R') => {",
        "pending",
    ),
    (
        "kludge-tab-db/src/lib.rs",
        "KeyCode::Char('D') => self.start_drop(),",
        "pending",
    ),
    (
        "kludge-tab-db/src/lib.rs",
        "KeyCode::Char('C') => {",
        "pending",
    ),
    (
        "kludge-tab-db/src/lib.rs",
        "KeyCode::Char('M') => {",
        "pending",
    ),
    // kludge-tab-editor
    // Y: every variable (yank-all in the debug Variables pane)
    (
        "kludge-tab-editor/src/dap_vars.rs",
        "KeyCode::Char('Y') => {",
        "vim",
    ),
    // kludge-tab-explorer
    (
        "kludge-tab-explorer/src/lib.rs",
        "KeyCode::Char('O') => {",
        "pending",
    ),
    (
        "kludge-tab-explorer/src/lib.rs",
        "KeyCode::Char('R') => self.refresh(),",
        "pending",
    ),
    (
        "kludge-tab-explorer/src/lib.rs",
        "KeyCode::Char('M') => self.mark_all(),",
        "pending",
    ),
    (
        "kludge-tab-explorer/src/lib.rs",
        "KeyCode::Char('D') => self.start_delete(),",
        "pending",
    ),
    (
        "kludge-tab-explorer/src/lib.rs",
        "KeyCode::Char('X') => self.start_permanent_delete(),",
        "pending",
    ),
    (
        "kludge-tab-explorer/src/lib.rs",
        "KeyCode::Char('S') => {",
        "pending",
    ),
    (
        "kludge-tab-explorer/src/lib.rs",
        "KeyCode::Char('L') => self.follow_link(),",
        "pending",
    ),
    (
        "kludge-tab-explorer/src/lib.rs",
        "KeyCode::Char('E') => {",
        "pending",
    ),
    (
        "kludge-tab-explorer/src/lib.rs",
        "KeyCode::Char('I') => {",
        "pending",
    ),
    (
        "kludge-tab-explorer/src/lib.rs",
        "KeyCode::Char('O') => self.open_external(),",
        "pending",
    ),
    (
        "kludge-tab-explorer/src/lib.rs",
        "KeyCode::Char('Y') => self.copy_path_to_clipboard(),",
        "pending",
    ),
    // kludge-tab-git
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('A') => self.start_amend(false),",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('R') => {",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('M') => self.open_list(views::ListKind::Submodules),",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('R') if bisecting => self.bisect_mark(\"reset\"),",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('B') => self.start_bisect(),",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('C') => self.cherry_pick(),",
        "pending",
    ),
    // V: a commit range in the Log (visual line)
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('V') => {",
        "vim",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('T') => self.open_list(views::ListKind::Tags),",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('Z') => self.open_reflog(),",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('Y') if self.in_progress.is_some() => return false,",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('Y') => {",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('M') => {",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('S') => {",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('L') => {",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('O') => {",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('Z') => {",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('R') => {",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('R') => self.refresh_all(),",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('B') => self.set_focus(Pane::Branches),",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('S') => self.set_focus(Pane::Status),",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('L') => self.set_focus(Pane::Log),",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('D') => self.set_focus(Pane::Diff),",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('O') => self.set_focus(Pane::Prs),",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('Z') => self.set_focus(Pane::Stashes),",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('U') => {",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('W') => {",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('P') => self.open_push(),",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('H') => self.open_prs(),",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('T') => self.open_stashes(),",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('M') => self.open_conflicts_review(),",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('I') => {",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('Y') => self.continue_in_progress(),",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('N') => self.abort_in_progress(),",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('R') => {",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('R') => {",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Enter | KeyCode::Char('l') | KeyCode::Char('D') => {",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('J') => {",
        "pending",
    ),
    (
        "kludge-tab-git/src/lib.rs",
        "KeyCode::Char('K') => {",
        "pending",
    ),
    (
        "kludge-tab-git/src/views.rs",
        "KeyCode::Esc | KeyCode::Char('Z') => {",
        "pending",
    ),
    (
        "kludge-tab-git/src/views.rs",
        "KeyCode::Char('R') => {",
        "pending",
    ),
    (
        "kludge-tab-git/src/review/mod.rs",
        "KeyCode::Char('A') => ReviewEvent::Approve,",
        "pending",
    ),
    // `U` unstage all, as in the Status pane (either review column).
    (
        "kludge-tab-git/src/review/mod.rs",
        "KeyCode::Char('U') => return self.stage_all(true).into_iter().collect(),",
        "pending",
    ),
    (
        "kludge-tab-git/src/review/mod.rs",
        "KeyCode::Char('R') => ReviewEvent::RequestChanges,",
        "pending",
    ),
    (
        "kludge-tab-git/src/review/mod.rs",
        "KeyCode::Char('C') => ReviewEvent::Comment,",
        "pending",
    ),
    (
        "kludge-tab-git/src/review/mod.rs",
        "KeyCode::Char('R') => vec![Cmd::Reload],",
        "pending",
    ),
    (
        "kludge-tab-git/src/review/mod.rs",
        "KeyCode::Char('R') => return vec![Cmd::Reload],",
        "pending",
    ),
    (
        "kludge-tab-git/src/review/mod.rs",
        "KeyCode::Char('R') => vec![Cmd::Reload],",
        "pending",
    ),
    (
        "kludge-tab-git/src/review/mod.rs",
        "KeyCode::Char('R') => return vec![Cmd::Reload],",
        "pending",
    ),
    (
        "kludge-tab-git/src/review/mod.rs",
        "KeyCode::Char('J') => {",
        "pending",
    ),
    (
        "kludge-tab-git/src/review/mod.rs",
        "KeyCode::Char('K') => {",
        "pending",
    ),
    (
        "kludge-tab-git/src/review/mod.rs",
        "KeyCode::Char('X') => {",
        "pending",
    ),
    // kludge-tab-http
    (
        "kludge-tab-http/src/cookies.rs",
        "KeyCode::Char('H') => self.cycle_side_view(false),",
        "pending",
    ),
    (
        "kludge-tab-http/src/cookies.rs",
        "KeyCode::Char('L') => self.cycle_side_view(true),",
        "pending",
    ),
    (
        "kludge-tab-http/src/cookies.rs",
        "KeyCode::Char('D') => {",
        "pending",
    ),
    (
        "kludge-tab-http/src/cookies.rs",
        "KeyCode::Char('X') => {",
        "pending",
    ),
    (
        "kludge-tab-http/src/history.rs",
        "KeyCode::Char('X') if !self.history_cache.is_empty() => {",
        "pending",
    ),
    (
        "kludge-tab-http/src/lib.rs",
        "KeyCode::Char('T') => return self.cycle_tab(-1),",
        "pending",
    ),
    (
        "kludge-tab-http/src/lib.rs",
        "KeyCode::Char('C') => {",
        "pending",
    ),
    (
        "kludge-tab-http/src/lib.rs",
        "KeyCode::Char('S') => self.save_current(),",
        "pending",
    ),
    (
        "kludge-tab-http/src/lib.rs",
        "KeyCode::Char('A') => self.start_new_collection(),",
        "pending",
    ),
    (
        "kludge-tab-http/src/lib.rs",
        "KeyCode::Char('E') => self.focus_profiles(),",
        "pending",
    ),
    (
        "kludge-tab-http/src/lib.rs",
        "KeyCode::Char('I') => self.import_curl_from_clipboard(),",
        "pending",
    ),
    (
        "kludge-tab-http/src/lib.rs",
        "KeyCode::Char('Y') => self.copy_url_part(UrlPart::Full),",
        "pending",
    ),
    (
        "kludge-tab-http/src/lib.rs",
        "KeyCode::Char('H') => self.cycle_side_view(false),",
        "pending",
    ),
    (
        "kludge-tab-http/src/lib.rs",
        "KeyCode::Char('L') => self.cycle_side_view(true),",
        "pending",
    ),
    (
        "kludge-tab-http/src/lib.rs",
        "KeyCode::Char('M') => {",
        "pending",
    ),
    (
        "kludge-tab-http/src/lib.rs",
        "if matches!(code, KeyCode::Char('T')) {",
        "pending",
    ),
    (
        "kludge-tab-http/src/lib.rs",
        "if matches!(code, KeyCode::Char('T')) {",
        "pending",
    ),
    (
        "kludge-tab-http/src/profiles.rs",
        "|| matches!(key.code, KeyCode::Char('I' | 'E' | 'C' | 'D' | 'n'));",
        "pending",
    ),
    (
        "kludge-tab-http/src/profiles.rs",
        "KeyCode::Char('H') => self.cycle_side_view(false),",
        "pending",
    ),
    (
        "kludge-tab-http/src/profiles.rs",
        "KeyCode::Char('L') => self.cycle_side_view(true),",
        "pending",
    ),
    (
        "kludge-tab-http/src/profiles.rs",
        "KeyCode::Char('R') => self.prof_open_raw(),",
        "pending",
    ),
    (
        "kludge-tab-http/src/resp_tools.rs",
        "KeyCode::Char('D') => {",
        "pending",
    ),
    (
        "kludge-tab-http/src/response.rs",
        "KeyCode::Char('C') => {",
        "pending",
    ),
    (
        "kludge-tab-http/src/response.rs",
        "KeyCode::Char('H') | KeyCode::BackTab => {",
        "pending",
    ),
    (
        "kludge-tab-http/src/response.rs",
        "KeyCode::Char('L') | KeyCode::Tab => {",
        "pending",
    ),
    // Y: the whole body (the viewer's yank-all)
    (
        "kludge-tab-http/src/response.rs",
        "KeyCode::Char('Y') => {",
        "vim",
    ),
    (
        "kludge-tab-http/src/response.rs",
        "KeyCode::Char('D') if matches!(self.response, ResponseState::Done(_)) => {",
        "pending",
    ),
    (
        "kludge-tab-http/src/runner.rs",
        "KeyCode::Char('H') if v.run > 0 => {",
        "pending",
    ),
    (
        "kludge-tab-http/src/runner.rs",
        "KeyCode::Char('L') if v.run + 1 < n_runs => {",
        "pending",
    ),
    (
        "kludge-tab-http/src/tree.rs",
        "KeyCode::Char('R') => self.fold_all(true),",
        "pending",
    ),
    (
        "kludge-tab-http/src/tree.rs",
        "KeyCode::Char('M') => self.fold_all(false),",
        "pending",
    ),
    (
        "kludge-tab-http/src/tree.rs",
        "KeyCode::Char('N') => self.start_tree_new(true),",
        "pending",
    ),
    (
        "kludge-tab-http/src/tree.rs",
        "KeyCode::Char('J') => self.reorder(1),",
        "pending",
    ),
    (
        "kludge-tab-http/src/tree.rs",
        "KeyCode::Char('K') => self.reorder(-1),",
        "pending",
    ),
    (
        "kludge-tab-http/src/tree.rs",
        "KeyCode::Char('I') => self.start_import(),",
        "pending",
    ),
    (
        "kludge-tab-http/src/tree.rs",
        "KeyCode::Char('X') => self.start_export(),",
        "pending",
    ),
    (
        "kludge-tab-http/src/tree.rs",
        "KeyCode::Char('C') => self.focus_cookies(),",
        "pending",
    ),
    (
        "kludge-tab-http/src/tree.rs",
        "KeyCode::Char('R') => self.refresh_cursor_collection(),",
        "pending",
    ),
    // kludge-tab-notes
    (
        "kludge-tab-notes/src/features.rs",
        "KeyCode::Char('L') => self.load_embedder(),",
        "pending",
    ),
    (
        "kludge-tab-notes/src/features.rs",
        "KeyCode::Esc | KeyCode::Char('T') | KeyCode::Char('q') => self.mode = Mode::Browse,",
        "pending",
    ),
    (
        "kludge-tab-notes/src/lib.rs",
        "KeyCode::Char('T') => self.open_trash(),",
        "pending",
    ),
    (
        "kludge-tab-notes/src/lib.rs",
        "KeyCode::Char('I') => self.mode = Mode::ImportPrompt(String::new()),",
        "pending",
    ),
    (
        "kludge-tab-notes/src/lib.rs",
        "KeyCode::Char('L') => self.load_embedder(),",
        "pending",
    ),
    (
        "kludge-tab-notes/src/lib.rs",
        "KeyCode::Char('R') => {",
        "pending",
    ),
    (
        "kludge-tab-notes/src/lib.rs",
        "KeyCode::Char('O') => self.open_external(),",
        "pending",
    ),
    (
        "kludge-tab-notes/src/lib.rs",
        "KeyCode::Char('P') => self.toggle_pin_at_cursor(),",
        "pending",
    ),
    (
        "kludge-tab-notes/src/lib.rs",
        "KeyCode::Char('C') => self.mode = Mode::CategoryFilter(String::new()),",
        "pending",
    ),
    (
        "kludge-tab-notes/src/lib.rs",
        "KeyCode::Char('E') => self.mode = Mode::ExportPrompt(String::new()),",
        "pending",
    ),
    (
        "kludge-tab-notes/src/lib.rs",
        "| KeyCode::Char('f' | 'P' | 't' | 'C' | 's' | 'R' | 'r' | 'O' | 'T' | 'L') => {",
        "pending",
    ),
    // kludge-tab-settings
    (
        "kludge-tab-settings/src/env.rs",
        "let to_grid = !tree || matches!(key.code, KeyCode::Char('I' | 'E' | 'C' | 'n' | 'D'));",
        "pending",
    ),
    (
        "kludge-tab-settings/src/env.rs",
        "KeyCode::Char('Y') => self.env_yank_all(),",
        "pending",
    ),
    (
        "kludge-tab-settings/src/env.rs",
        "KeyCode::Char('P') => self.env_start_replace(),",
        "pending",
    ),
    (
        "kludge-tab-settings/src/env.rs",
        "KeyCode::Char('R') => self.env_open_raw(),",
        "pending",
    ),
    (
        "kludge-tab-settings/src/lib.rs",
        "KeyCode::Char('A') => {",
        "pending",
    ),
    (
        "kludge-tab-settings/src/lib.rs",
        "KeyCode::Char('Y') => self.yank_doc(),",
        "pending",
    ),
    (
        "kludge-tab-settings/src/lib.rs",
        "KeyCode::Char('P') => self.start_replace_doc(),",
        "pending",
    ),
    (
        "kludge-tab-settings/src/lib.rs",
        "KeyCode::Char('R') => {",
        "pending",
    ),
];

#[test]
fn no_bare_space_bindings() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let found = offenders(&crates);
    assert!(
        found.is_empty(),
        "a tab binds a bare Space (the leader) - move it to `t` / `m` / `Enter`:\n{}",
        found.join("\n")
    );
}

#[test]
fn the_scanner_tells_a_binding_from_a_value() {
    for bound in [
        "            KeyCode::Char(' ') => self.toggle_mark(),",
        "            KeyCode::Char(' ') | KeyCode::Left => x,",
        "        if matches!(key.code, KeyCode::Char(' ')) {",
        "        if let KeyCode::Char(' ') = key.code {",
        "        if key.code == KeyCode::Char(' ') {",
    ] {
        assert!(binds_space(bound), "{bound}");
    }
    for value in [
        "        press(&mut app, KeyCode::Char(' '), KeyModifiers::NONE);",
        "        \"space\" => KeyCode::Char(' '),",
        "        // KeyCode::Char(' ') => old binding",
        "            KeyCode::Char('t') => self.toggle(),",
    ] {
        assert!(!binds_space(value), "{value}");
    }

    // Capitals: the same binding-vs-value test, plus a pattern split over
    // lines and a capital inside `Char('a' | 'B')`.
    let one = |l: &str| bound_capitals(l, "", "");
    for (bound, want) in [
        (
            "            KeyCode::Char('D') => self.start_drop(),",
            vec!['D'],
        ),
        ("        if matches!(code, KeyCode::Char('T')) {", vec!['T']),
        ("        if let KeyCode::Char('R') = key.code {", vec!['R']),
        ("        if key.code == KeyCode::Char('S') {", vec!['S']),
        (
            "            KeyCode::Char('I' | 'E' | 'n') if x => {",
            vec!['I', 'E'],
        ),
        (
            "            KeyCode::Esc | KeyCode::Char('Z') => {",
            vec!['Z'],
        ),
        (
            "            | KeyCode::Char('W') | KeyCode::Esc => x,",
            vec!['W'],
        ),
    ] {
        assert_eq!(one(bound), want, "{bound}");
    }
    // The first line of a split pattern: its `=>` is on the next line.
    assert_eq!(
        bound_capitals(
            "            KeyCode::Char('Q')",
            "",
            "            | KeyCode::Esc => x,"
        ),
        vec!['Q']
    );
    for value in [
        "        press(&mut app, KeyCode::Char('D'), NONE);",
        "        press(&mut app, KeyCode::Char('P'), KeyModifiers::SHIFT);",
        "        let ev = KeyEvent::new(KeyCode::Char('A'), KeyModifiers::CONTROL);",
        "        // KeyCode::Char('R') => old binding",
        "            KeyCode::Char('y') | KeyCode::Char('Y') => self.confirm(),",
        "            KeyCode::Char('p' | 'P') => Self::ProfilePicker,",
        "            KeyCode::Char('G') => self.last(),",
        "            KeyCode::Char('t') => self.toggle(),",
        "            KeyCode::Char(c @ ('=' | '-')) => self.bump(c),",
    ] {
        assert!(one(value).is_empty(), "{value}");
    }
    // A split alias: the lowercase on the line before.
    assert!(
        bound_capitals(
            "                | (Phase::Confirm, KeyCode::Char('Y'))",
            "                (Phase::Confirm, KeyCode::Char('y'))",
            "                    => self.yes(),",
        )
        .is_empty()
    );
}

/// kludge binds no capital letter it invented (root `CLAUDE.md`, "No
/// capital-letter bindings either"): every one left is a [`CAPITAL_ALLOW`]
/// entry.
#[test]
fn no_capital_bindings() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let found = capital_offenders(&crates);
    assert!(
        found.is_empty(),
        "a capital-letter key binding:\n{}\n\nkludge binds no shifted letter it invents (a tab command, a popup key, a \
         leader chord): use a lowercase letter, a two-key lowercase chord or an F-key. vim's own \
         vocabulary in a viewer goes in key_scan::CAPITAL_ALLOW as \"vim\"; see \
         docs/plans/no-capital-keybinds.md.",
        found.join("\n")
    );
}

/// Each [`CAPITAL_ALLOW`] entry still names a line that binds a capital
/// (as many such lines as it has entries), so a remap that forgets to
/// delete its entry fails, and the list only shrinks.
#[test]
fn every_capital_allow_entry_still_matches_a_line() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut stale = Vec::new();
    for (i, (file, text, why)) in CAPITAL_ALLOW.iter().enumerate() {
        assert!(
            matches!(*why, "vim" | "pending"),
            "{file}: `{text}`: why is `{why}`"
        );
        let want = CAPITAL_ALLOW[..=i]
            .iter()
            .filter(|(f, t, _)| f == file && t == text)
            .count();
        let src = std::fs::read_to_string(crates.join(file)).unwrap_or_default();
        let lines: Vec<&str> = src.lines().collect();
        let have = (0..lines.len())
            .filter(|&j| {
                let prev = if j > 0 { lines[j - 1] } else { "" };
                let next = lines.get(j + 1).copied().unwrap_or("");
                lines[j].trim() == *text && !bound_capitals(lines[j], prev, next).is_empty()
            })
            .count();
        if have < want {
            stale.push(format!("{file}: {text}"));
        }
    }
    assert!(
        stale.is_empty(),
        "CAPITAL_ALLOW entries that match no capital binding any more - delete them:\n{}",
        stale.join("\n")
    );
}
