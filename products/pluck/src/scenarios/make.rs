//! Make targets (3.52.0, the user's "on pluck when i run make commands
//! seem like they spin up a new terminal session. they should be done on
//! plucks own ui"): Enter runs the real `make` in the panel's run view,
//! `Ctrl+k` stops its whole process group, `Shift+Enter` gives it a Ply
//! tab instead.

use super::common::*;

/// A Makefile whose `test` prints a line, waits for the file `cue`, then
/// prints another: the first line on screen before the second exists is
/// output as it comes.
fn waiting_makefile(cue: &str) -> String {
    format!(
        "test: ## Run the tests\n\t@echo testing shop\n\t@while [ ! -e {cue} ]; do sleep 0.05; done\n\t@echo all green\n\n\
         build: ## Build it\n\t@echo building\n"
    )
}

scenario! {
    /// 3.52.0: Enter on `make test` streams make's output into the panel's
    /// run view, its end `exit 0 · …` and the footer's `done`; no Ply
    /// session or tab is made for it (a scratch plyd is up to show it).
    fn enter_on_a_make_row_runs_it_in_the_panels_own_run_view(sc) {
        sc.start_ply();
        let cue = sc.path("go").display().to_string();
        sc.shop(&waiting_makefile(&cue));
        let mut p = sc.panel();
        open_project(&mut p, "shop");
        p.select("make test");
        p.key(Key::Enter);
        // Its first line while make still runs: no terminal, the panel.
        p.wait_text("testing shop");
        assert!(!p.screen().has("all green"), "{}", p.screen().dump());
        assert!(p.screen().has("make test in ~/work/shop"), "{}", p.screen().dump());
        sc.write("go", "");
        p.wait_text("all green");
        p.wait_text("exit 0");
        p.wait_said("make - shop: test: done");
        // Nothing went to Ply: no session, no pane.
        let ls = sc.ls();
        assert_eq!(ls.as_array().map(Vec::len), Some(0), "a Ply session was made: {ls}");
    }
}

scenario! {
    /// 3.52.0: `Ctrl+k` in the run view sends one SIGTERM to make's
    /// process group: make, its recipe's shell and what that started are
    /// all gone, and the view says `stopped`.
    fn ctrl_k_stops_makes_whole_process_group(sc) {
        let pids = sc.path("pids").display().to_string();
        let linger = sc.linger();
        sc.shop(&format!(
            "test:\n\t@echo started; {linger} & echo $$! > {pids}.child; echo $$$$ > {pids}.shell; wait\n"
        ));
        let mut p = sc.panel();
        open_project(&mut p, "shop");
        p.select("make test");
        p.key(Key::Enter);
        p.wait_text("started");
        let pid = |what: &str| -> u32 {
            let mut v = 0;
            wait_for(&format!("the recipe's {what} pid"), REACT, || {
                v = sc.read(&format!("pids.{what}")).trim().parse().unwrap_or(0);
                v != 0
            });
            v
        };
        let (shell, child) = (pid("shell"), pid("child"));
        assert!(procs::alive(shell) && procs::alive(child));
        p.ctrl(Key::K);
        p.wait_text("stopped");
        for (what, pid) in [("the recipe's shell", shell), ("what it started", child)] {
            assert!(
                procs::gone_within(pid, REACT),
                "{what} ({pid}) still runs after Ctrl+k\n{}",
                p.screen().dump()
            );
        }
    }
}

scenario! {
    /// 3.52.0: `Shift+Enter` on a make row runs it in a Ply tab, 3.50.0's
    /// way: session `issei` (no Ply window is open), tab `make - shop:
    /// test`, make running in its pane; the panel starts no make itself.
    fn shift_enter_on_a_make_row_runs_it_in_a_ply_tab(sc) {
        sc.start_ply();
        let cue = sc.path("go").display().to_string();
        sc.shop(&waiting_makefile(&cue));
        let mut p = sc.panel();
        open_project(&mut p, "shop");
        p.select("make test");
        p.shift(Key::Enter);
        let mut found = None;
        wait_for("a `make - shop: test` pane in Ply", REACT, || {
            p.frame();
            found = panes(&sc.ls())
                .into_iter()
                .find(|x| x.name == "make - shop: test");
            found.is_some()
        });
        let pane = found.unwrap();
        assert_eq!(pane.session, "issei", "{}", sc.ls());
        assert_eq!(pane.tab_name, "make - shop: test", "{}", sc.ls());
        // make's recipe runs in that pane: its first line is in the pane,
        // the program under Ply's `--keep` is make itself.
        let keep = procs::table()
            .into_iter()
            .find(|(_, _, c)| c.contains("ply __keep") && c.contains("make test"));
        assert!(keep.is_some(), "no `ply __keep -- make test`: {}", sc.ls());
        // The panel ran nothing itself: no run view, no output of its own.
        assert!(!p.screen().has("testing shop"), "{}", p.screen().dump());
        sc.write("go", "");
    }
}
