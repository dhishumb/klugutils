//! A secret value (the fixture `.env`'s `API_TOKEN` / `DB_PASSWORD`)
//! never reaches a screen, a command line (`ps`) or what issei itself
//! writes to an events file or stdout.
//!
//! One documented exception, kept as it is: an `output` event carries
//! an app's line as the app printed it - an app that prints its secret
//! prints it there (docs/security.md, "App output": "that is the app's
//! choice"). The TUI masks it, and so does a `fail` event's `tail`
//! (`failures.rs`).

use crate::common::*;

fn holds_a_secret(text: &str) -> bool {
    text.contains(TOKEN) || text.contains(PASSWORD)
}

#[test]
fn a_secret_is_never_in_argv_issei_s_own_output_or_events() {
    let h = Home::new("secret-cli");
    let _acme = Acme::new(&h);
    for args in [
        &["env", "show", "acme"][..],
        &["env", "show", "acme", "--json"],
        &["dbenv", "acme", "--json"],
        &["env", "diff", "acme", "--all"],
        &["master"],
        &["list", "--json"],
    ] {
        let out = h.issei(args);
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            !holds_a_secret(&text),
            "issei {args:?} printed a secret:\n{text}"
        );
    }

    let mut l = h.launch(&["acme"]);
    l.wait_type("all_up");
    // Every process on the machine: none has a secret in its arguments
    // (issei hands values over in the app's `.env` and environment).
    let leaked: Vec<_> = procs::table()
        .into_iter()
        .filter(|(_, _, c)| holds_a_secret(c))
        .collect();
    assert!(leaked.is_empty(), "a secret in argv: {leaked:?}");
    l.term();
    for e in l.events().iter().filter(|e| e["type"] != "output") {
        assert!(!holds_a_secret(&e.to_string()), "issei's own event: {e}");
    }
    assert!(!holds_a_secret(&l.stdout()), "stdout:\n{}", l.stdout());
    assert!(!holds_a_secret(&l.stderr()));
    drop(l);
    h.finish();
}

/// The env tab masks the secrets of every env column, and a run's log
/// in the run tab never shows them - on any frame drawn, not only the
/// last.
#[test]
fn the_tui_never_draws_a_secret() {
    let h = Home::new("secret-tui");
    let _acme = Acme::new(&h);
    let t = h.tui(36, 140);
    t.watch(TOKEN);
    t.watch(PASSWORD);
    wait_ready(&t);
    t.keys(&["3"]);
    t.wait_text("API_TOKEN", REACT);
    // The grid's mask is a row of dots.
    t.wait_until("the secret rows masked", REACT, |s| {
        s.find("API_TOKEN")
            .is_some_and(|(r, _)| s.row(r).contains("••••"))
            && s.find("DB_PASSWORD")
                .is_some_and(|(r, _)| s.row(r).contains("••••"))
    });
    t.keys(&["2"]);
    t.wait_text("apps of acme", REACT);
    t.keys(&[TAB]);
    t.wait_text("Enter run", REACT);
    t.keys(&[ENTER]);
    t.wait_text("api serving on", REACT);
    t.keys(&["q"]);
    t.wait_text("Stop 1 running app(s)", REACT);
    t.keys(&["y"]);
    let mut t = t;
    assert_eq!(t.wait_exit(REACT), Some(0));
    assert!(!t.seen(TOKEN) && !t.seen(PASSWORD), "a secret was drawn");
    drop(t);
    h.finish();
}
