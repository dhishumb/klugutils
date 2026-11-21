//! Guide guard: the keys live in `docs/guides/keys.md`, generated from
//! the code's key tables (`app::help_reference_tests::keys_md_is_current`),
//! and nowhere else. A guide is a task walkthrough that links to
//! `keys.md#<tab>`; a markdown table headed `Key` / `Keys` in one is a
//! second copy that drifts (docs/plans/help-one-source.md).
//!
//! [`KEY_TABLE_ALLOW`] would name a guide allowed to carry such a table.
//! It is empty since every guide became a walkthrough (8.7.0), and it
//! stays: a new `Key` table in any guide fails, and an entry whose guide
//! no longer has one fails, so the list can only stay empty or shrink.
//! (A table of TOML keys headed `Key` counts too: head it `Setting`.)

use std::path::{Path, PathBuf};

/// Guides allowed a `Key` table. Empty: no guide carries one, and a new
/// one is rewritten as a walkthrough (or, for a table of config keys,
/// re-headed `Setting`) rather than added here.
const KEY_TABLE_ALLOW: &[&str] = &[];

/// The generated reference: the one place keys are listed.
const KEYS_MD: &str = "keys.md";

fn guides_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/guides")
}

/// The 1-based lines of `text` that head a markdown table whose first
/// cell is `Key` / `Keys` (any case), outside fenced blocks.
fn key_table_lines(text: &str) -> Vec<usize> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut fence = false;
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim();
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = !fence;
            continue;
        }
        if fence || !t.starts_with('|') {
            continue;
        }
        let Some(next) = lines.get(i + 1) else { continue };
        let sep = next.trim().trim_start_matches('|').trim_start();
        let is_sep = sep.starts_with("--") || sep.starts_with(":-");
        if !is_sep {
            continue;
        }
        let first = t.trim_start_matches('|').split('|').next().unwrap_or("").trim();
        if first.eq_ignore_ascii_case("key") || first.eq_ignore_ascii_case("keys") {
            out.push(i + 1);
        }
    }
    out
}

/// Every guide (file name, text), sorted.
fn guides() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = std::fs::read_dir(guides_dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "md"))
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            (name, std::fs::read_to_string(&p).unwrap())
        })
        .collect();
    out.sort();
    out
}

/// No guide but `keys.md` (and the ones still on [`KEY_TABLE_ALLOW`])
/// holds a table headed `Key`.
#[test]
fn no_key_tables_in_guides() {
    let mut bad = Vec::new();
    for (name, text) in guides() {
        if name == KEYS_MD || KEY_TABLE_ALLOW.contains(&name.as_str()) {
            continue;
        }
        for n in key_table_lines(&text) {
            bad.push(format!("docs/guides/{name}:{n}"));
        }
    }
    assert!(
        bad.is_empty(),
        "a guide lists keys in a `Key` table; keys live in docs/guides/keys.md (generated from \
         the tab's HelpTable) - link to keys.md#<tab> and write the guide as a walkthrough:\n{}",
        bad.join("\n")
    );
}

/// Each [`KEY_TABLE_ALLOW`] entry is a guide that still has a `Key`
/// table: a cleared guide comes off the list.
#[test]
fn every_key_table_allow_entry_still_has_one() {
    let all = guides();
    let mut stale = Vec::new();
    for name in KEY_TABLE_ALLOW {
        match all.iter().find(|(n, _)| n == name) {
            Some((_, text)) if !key_table_lines(text).is_empty() => {}
            Some(_) => stale.push(format!("{name}: no `Key` table any more")),
            None => stale.push(format!("{name}: no such guide")),
        }
    }
    assert!(
        stale.is_empty(),
        "KEY_TABLE_ALLOW entries to delete (guide_scan.rs):\n{}",
        stale.join("\n")
    );
}

/// The scanner finds a header row, not a body row, a fence or another
/// first cell.
#[test]
fn the_scanner_finds_key_headers_only() {
    let text = "intro\n\n| Key | Action |\n| --- | --- |\n| `j` | down |\n\n```\n| Keys | x |\n|---|---|\n```\n\n\
| Flag | |\n| --- | --- |\n|keys|what|\n|:--|--|\n| `Key` | not a header |\n";
    assert_eq!(key_table_lines(text), [3, 14]);
}
