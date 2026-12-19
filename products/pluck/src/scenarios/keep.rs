//! Unreleased: "we should not be holding on for things more than a day"
//! (the user). The daemon runs for weeks with the panel hidden; what a
//! source keeps for convenience is swept once an hour, also while hidden
//! (`app::keep`), and what the panel shows or keeps tucked away is never
//! swept.

use std::time::Duration;

use egui::Modifiers;

use super::common::*;

const MAKEFILE: &str = "test: ## Run the tests\n\t@echo ok\n\nbuild: ## Build it\n\t@echo built\n";

/// A day and a minute.
const DAY: Duration = Duration::from_secs(24 * 60 * 60 + 60);

scenario! {
    /// The project's level listed again and again (`Ctrl+r`, as each
    /// open past a minute does) used to leave every listing's rows in
    /// Issei's arena for the life of the daemon. The hourly sweep frees
    /// them while the panel shows the level: the rows, the highlight and
    /// the footer stay as they were.
    fn the_hourly_sweep_frees_old_listings_and_keeps_the_rows_shown(sc) {
        sc.shop(MAKEFILE);
        let mut p = sc.panel();
        open_project(&mut p, "shop");
        let first = p.issei_arena().0;
        for _ in 0..8 {
            // Up to All projects, listed again there, and back in.
            p.key(Key::Escape);
            p.wait("All projects' rows", |s| s.has("shop") && !s.has("make test"));
            p.ctrl(Key::R);
            p.wait_text("shop");
            p.select("shop");
            p.key(Key::Enter);
            p.wait_text("make test");
        }
        p.select("make build");
        let (grown, _, _) = p.issei_arena();
        assert!(grown > first + 8, "each listing made nodes: {first} then {grown}");
        let before = p.frame().clone();
        let after = p.later(Duration::from_secs(3601)).clone();
        let (alive, _, misses) = p.issei_arena();
        assert!(alive <= first + 4, "the sweep left {alive} nodes (first {first}, grown {grown})");
        assert_eq!(misses, 0, "no freed node was read");
        assert_eq!(after.body, before.body, "{}", after.dump());
        assert_eq!(after.selected_line(), before.selected_line());
        // Enter still runs the row highlighted.
        p.key(Key::Enter);
        p.wait_text("built");
    }
}

scenario! {
    /// Tucked away, the view is the panel's: a day on, the project's rows
    /// come back as they were. Hidden (not tucked), Issei drops what it
    /// listed a day on, with no frame drawn; the next open lists it again.
    fn a_day_on_a_tucked_view_stays_and_a_hidden_panel_lets_go(sc) {
        sc.shop(MAKEFILE);
        let mut p = sc.panel();
        open_project(&mut p, "shop");
        p.select("make build");
        let before = p.frame().clone();
        p.press(Key::H, Modifiers::CTRL | Modifiers::SHIFT);
        p.wait("tucked away", |s| !s.visible);
        p.later(DAY);
        let kept = p.issei_arena().0;
        // The global tuck key (`main::dispatch`'s `Untuck`).
        p.send(crate::Event::Untuck);
        let back = p.wait("back from tucked", |s| s.visible).clone();
        assert_eq!(back.body, before.body, "{}", back.dump());
        assert_eq!(back.selected_line(), before.selected_line());
        // Hidden for good this time: a day on, only the menu's own nodes.
        p.send(crate::Event::Toggle);
        p.wait("hidden", |s| !s.visible);
        p.later(DAY * 2);
        let (alive, _, misses) = p.issei_arena();
        assert!(alive < kept, "{alive} nodes after, {kept} while tucked");
        assert_eq!(misses, 0);
        open_project(&mut p, "shop");
        p.select("make build");
        p.key(Key::Enter);
        p.wait_text("built");
    }
}
