//! The user's report (8.20.1): "when i open kl in project and if i open
//! a file that is nested down and then open explorer, the default view is
//! just the folder for the file and not the project root". `<leader> e`
//! shows the project's tree with the file revealed and the cursor on it.

use crate::common::*;
use std::path::Path;

/// The explorer sidebar's columns (28 wide at the left edge).
const TREE: (u16, u16) = (0, 28);

/// The search modal's mode row.
const SEARCH: &str = "Files  |  Text";

/// `kl` in `cwd`, `F3` (the file search) for `query` until `listed` (the
/// path as the search shows it) is a result, `Enter` opens the file, then
/// `<leader> e`.
fn open_then_explore(s: &Scratch, cwd: &Path, query: &str, listed: &str, file_line: &str) -> Term {
    let t = s.client(&[], cwd, 30, 110);
    wait_ready(&t);
    t.keys(&[F3]);
    t.type_text(query);
    t.wait_text(listed, REACT);
    t.keys(&[ENTER]);
    t.wait_until("the file open and the search closed", REACT, |s| {
        s.contains(file_line) && !s.contains(SEARCH)
    });
    t.keys(&[SPACE, "e"]);
    t
}

/// The tree shows each of `rows` (a folder with its glyph: `- ` open, `+ `
/// closed - the footer, which names the root, never matches) and the
/// cursor is on `selected`.
#[track_caller]
fn tree_shows(t: &Term, rows: &[&str], selected: &str) {
    t.wait_until(
        &format!("the tree to show {rows:?} with the cursor on {selected}"),
        REACT,
        |s| {
            rows.iter().all(|r| s.find_in(r, TREE.0, TREE.1).is_some())
                && s.selected_in(selected, TREE.0, TREE.1)
        },
    );
}

#[test]
fn the_explorer_opens_on_the_project_root_with_the_nested_file_revealed() {
    let s = started("explorer-root");
    let proj = project(&s);
    let t = open_then_explore(
        &s,
        &proj,
        "deep.txt",
        "src/app/core/deep.txt",
        "deep file line one",
    );
    // The project's top level, the path down to the file open.
    tree_shows(
        &t,
        &[
            "+ docs",
            "- src",
            "README.txt",
            "- app",
            "- core",
            "deep.txt",
        ],
        "deep.txt",
    );
    drop(t);
    s.finish();
}

#[test]
fn the_explorer_started_in_a_subfolder_roots_there() {
    let s = started("explorer-sub");
    let proj = project(&s);
    let t = open_then_explore(
        &s,
        &proj.join("src"),
        "deep.txt",
        "src/app/core/deep.txt",
        "deep file line one",
    );
    tree_shows(&t, &["- app", "- core", "deep.txt"], "deep.txt");
    let shot = t.shot();
    assert!(
        shot.find_in("README.txt", TREE.0, TREE.1).is_none(),
        "{}",
        t.failure("rooted at src, not the project")
    );
    drop(t);
    s.finish();
}

#[test]
fn the_explorer_for_a_file_outside_any_project_roots_where_kl_started() {
    let s = started("explorer-loose");
    project(&s);
    let t = open_then_explore(
        &s,
        &s.path("home/loose"),
        "todo.txt",
        "notes/todo.txt",
        "todo",
    );
    tree_shows(&t, &["- notes", "todo.txt"], "todo.txt");
    drop(t);
    s.finish();
}
