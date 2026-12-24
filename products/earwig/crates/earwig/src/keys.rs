//! `earwig keys`: the window's keys in the help layout every klugutils
//! product shares (shared/klug-help), so `earwig keys --json` reads like
//! every other product's.
//!
//! The rows are the window's own key table (`earwig_ui::keys`), the one
//! the window's keys, its help and its hint row are built from, so what
//! this prints is what the window does: a new binding is a row there.

use klug_help::Help;

/// The rows, laid out by task as the window's help shows them.
pub fn help() -> Help {
    earwig_ui::keys::help()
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
        // The header, then the rows naming a flame graph: the This call
        // pane (read a request), its sub-tab keys, its Flame graph
        // sub-tab, the Whole program tab's.
        let tsv = out(&["flame".into()], false, true).unwrap();
        assert_eq!(tsv.lines().count(), 5, "{tsv}");
        assert!(out(&["nothing-like-this".into()], false, false).is_none());
    }
}
