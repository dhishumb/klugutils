//! `earwig keys`: the window's keys in the help layout every klugutils
//! product shares (shared/klug-help), so `earwig keys --json` reads like
//! every other product's.
//!
//! The window is mouse-first: it binds no shortcuts of its own beyond
//! egui's text editing. What is here is what the code does
//! (`earwig-ui/src/picker.rs`, `earwig-ui/src/table.rs`); a new binding
//! gets a row in the same change.

use klug_help::Help;

/// The rows, built from what the window does.
pub fn help() -> Help {
    let mut h = Help::new("earwig", "");
    h.typed("Enter", "in the filter box: open the only app that matches");
    h.typed(
        "Enter",
        "in the run box: start the command under earwig (as Run)",
    );
    h.typed("type", "in a table's filter box: keep the rows that match");
    h.product("Apps", "click", "open the app's session");
    h.product(
        "Apps",
        "⌘-click, ⇧-click",
        "select without opening (Open N opens them)",
    );
    h.product("Tables", "click a header", "sort by it; again to reverse");
    h.product("Profile", "click a frame", "zoom the flame graph to it");
    h
}

/// `earwig keys [query]` as text, `--json` or `--tsv`; `None` when the
/// query keeps nothing.
pub fn out(query: &[String], json: bool, tsv: bool) -> Option<String> {
    let help = help().filter(&query.join(" "));
    if help.is_empty() {
        return None;
    }
    Some(if json {
        help.to_json("earwig") + "\n"
    } else if tsv {
        help.to_tsv()
    } else {
        help.render(usize::MAX)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_print_in_the_shared_layout_and_filter() {
        let all = out(&[], false, false).unwrap();
        assert!(all.contains("Enter") && all.contains("sort"), "{all}");
        let json = out(&[], true, false).unwrap();
        assert!(json.contains("\"product\":\"earwig\""), "{json}");
        let tsv = out(&["flame".into()], false, true).unwrap();
        assert_eq!(tsv.lines().count(), 2, "{tsv}");
        assert!(out(&["nothing-like-this".into()], false, false).is_none());
    }
}
