//! The basics every view stands on: summon, type, filter, Enter; `Esc`
//! one level at a time, then hidden; every entry opens at any size; the
//! help knows every key a footer shows; a secret is never drawn in
//! clear unless revealed, and never in a child's argv.

use super::common::*;
use std::time::Duration;

/// The main menu, shown fresh (`Esc` until hidden, then the hotkey).
#[track_caller]
fn root(p: &mut Panel) {
    for _ in 0..8 {
        if !p.screen().visible {
            break;
        }
        p.key(Key::Escape);
    }
    p.summon();
    p.wait("the main menu", |s| s.has("Clipboard") && s.has("System"));
}

/// The first chunk of a row (its name, before its hint).
fn name_of(line: &str) -> String {
    line.trim_start_matches('▸')
        .trim()
        .split("  ")
        .next()
        .unwrap_or("")
        .to_string()
}

scenario! {
    /// Summon, type, the list filters to what matches, Enter runs that
    /// row's action: here the web search, which the Browser hands to its
    /// opener (recorded); then the panel hides.
    fn type_to_filter_then_enter_runs_the_rows_action(sc) {
        let mut p = sc.panel();
        root(&mut p);
        p.type_text("qqzxw");
        p.wait_text("Search Google: qqzxw");
        assert!(!p.screen().has("Clipboard"), "not filtered\n{}", p.screen().dump());
        p.select("Search Google: qqzxw");
        p.key(Key::Enter);
        wait_for("the search handed to the browser", REACT, || {
            p.frame();
            sc.read("calls/opened").contains("qqzxw")
        });
        let opened = sc.read("calls/opened");
        assert!(opened.contains("google"), "{opened}");
        p.wait("the panel to hide", |s| !s.visible);
    }
}

scenario! {
    /// `Esc` backs out one level at a time: a typed filter and its level
    /// first, then the level above, and at the top it hides; summoned
    /// again, the main menu is there.
    fn esc_backs_out_one_level_at_a_time_then_hides(sc) {
        let mut p = sc.panel();
        root(&mut p);
        p.select("Code");
        p.key(Key::Enter);
        p.wait("Code's level", |s| s.header.iter().any(|h| h.contains("Search Code")));
        p.select("Repos");
        p.key(Key::Enter);
        p.wait("Repos' level", |s| s.has("owner/repo"));
        p.key(Key::Escape);
        p.wait("back in Code", |s| s.header.iter().any(|h| h.starts_with("Search Code")));
        assert!(p.screen().visible);
        p.type_text("fo");
        p.wait_text("Folders");
        p.key(Key::Escape);
        p.wait("the main menu, the filter gone", |s| {
            s.header.first().is_some_and(|h| h.starts_with("Search") && !h.contains("Code"))
                && s.has("Clipboard")
        });
        assert_eq!(p.query(), "");
        assert!(p.screen().selected_line().starts_with("Code"), "{}", p.screen().dump());
        p.key(Key::Escape);
        p.wait("hidden", |s| !s.visible);
        p.summon();
        p.wait("the main menu again", |s| s.visible && s.has("Clipboard"));
    }
}

scenario! {
    /// Every entry of the main menu, and every entry of its groups,
    /// opens without a panic and draws, at a small and a large size; Esc
    /// comes back from each.
    fn every_entry_opens_at_a_small_and_a_large_size(sc) {
        sc.start_ply();
        sc.shop("test:\n\t@echo ok\n");
        let mut p = sc.panel();
        for (w, h) in [(420.0, 280.0), (1500.0, 1000.0)] {
            p.set_size(w, h);
            root(&mut p);
            // Each entry, and whether it is a group (`…  ›`).
            let tops: Vec<(String, bool)> = p
                .screen()
                .body
                .iter()
                .map(|l| (name_of(l), l.trim_end().ends_with('›')))
                .collect();
            assert!(tops.len() >= 6, "{}", p.screen().dump());
            for (top, group) in &tops {
                root(&mut p);
                p.select(top);
                p.key(Key::Enter);
                p.pump(Duration::from_millis(150));
                let s = p.screen().clone();
                assert!(s.visible, "{top} at {w}x{h} hid the panel\n{}", s.dump());
                assert!(
                    s.header.iter().any(|x| x.contains(top.as_str())) || !s.body.is_empty(),
                    "{top} at {w}x{h} drew nothing\n{}",
                    s.dump()
                );
                // A group: each of its entries.
                if *group {
                    let kids: Vec<String> = s.body.iter().map(|l| name_of(l)).collect();
                    for kid in kids {
                        // Settings is a program of its own (`pluck settings`, a
                        // window): a scenario never starts it.
                        if kid == "Settings" {
                            continue;
                        }
                        root(&mut p);
                        p.select(top);
                        p.key(Key::Enter);
                        p.wait_text(&kid);
                        p.select(&kid);
                        p.key(Key::Enter);
                        p.pump(Duration::from_millis(150));
                        let s = p.screen().clone();
                        assert!(s.visible, "{top} › {kid} at {w}x{h} hid the panel\n{}", s.dump());
                        assert!(!s.footer.is_empty(), "{top} › {kid}: no footer\n{}", s.dump());
                    }
                }
            }
        }
    }
}

/// The keys a footer names (`Enter open  Ctrl+r reload  Left/Right env`):
/// each chunk's first word, `a/b` as two.
fn footer_keys(footer: &str) -> Vec<String> {
    const NAMED: [&str; 12] = [
        "Enter",
        "Esc",
        "Left",
        "Right",
        "Up",
        "Down",
        "Space",
        "Home",
        "End",
        "Tab",
        "Backspace",
        "Delete",
    ];
    footer
        .split("  ")
        .filter_map(|chunk| chunk.split_whitespace().next())
        .flat_map(|w| w.split('/').map(str::to_string).collect::<Vec<_>>())
        .filter(|k| k.contains('+') || NAMED.contains(&k.as_str()))
        .collect()
}

/// Whether a help line names key `k`: as written, or in a shared form
/// (`Ctrl+g/k` names `Ctrl+g` and `Ctrl+k`; `Left/Right` both).
fn help_names(line: &str, k: &str) -> bool {
    let names = |w: &str| {
        let (prefix, keys) = match w.rfind('+') {
            Some(i) if i + 1 < w.len() => w.split_at(i + 1),
            _ => ("", w),
        };
        keys.split('/').any(|x| format!("{prefix}{x}") == k)
    };
    // As written (`Ctrl+,` is a key), or without the punctuation around
    // it in a sentence.
    line.split_whitespace().any(|w| {
        names(w)
            || names(
                w.trim_end_matches([',', ':', ';', ')'])
                    .trim_start_matches('('),
            )
    })
}

scenario! {
    /// The help (`Ctrl+/`) finds every key the footer shows, in each
    /// view visited: typed into its filter, a row names it.
    fn the_help_knows_every_key_a_footer_shows(sc) {
        sc.start_ply();
        sc.shop("test:\n\t@echo ok\n");
        let repo = sc.repo("src/alpha");
        std::fs::write(repo.join("notes.txt"), "new\n").unwrap();
        let linger = sc.linger();
        sc.ply_run("work", &repo, &["--new", "--tab"], &[&linger]);
        let mut p = sc.panel();
        let mut views: Vec<(String, String)> = Vec::new();
        let mut keep = |p: &Panel| {
            let s = p.screen();
            views.push((s.header.join(" "), s.footer.clone()));
        };
        root(&mut p);
        p.pump(Duration::from_millis(2500)); // the first show's message goes
        keep(&p);
        p.select("Code");
        p.key(Key::Enter);
        p.wait_text("Folders");
        keep(&p);
        p.select("Folders");
        p.key(Key::Enter);
        p.wait_text("alpha");
        p.select("alpha");
        keep(&p);
        p.key(Key::Enter);
        p.wait_text("Stashes");
        p.select("notes.txt");
        keep(&p);
        p.send(crate::Event::ShowIssei);
        p.wait_text("All projects");
        p.select("Run");
        p.key(Key::Enter);
        p.wait_text("shop");
        p.select("shop");
        keep(&p);
        // The help's filter searches every topic: one help, each key typed
        // into it and taken out again.
        p.ctrl(Key::Slash);
        p.wait_text("Help:");
        let mut missing = Vec::new();
        for (view, footer) in &views {
            let keys = footer_keys(footer);
            assert!(!keys.is_empty(), "{view}: no keys in {footer:?}");
            for k in keys {
                p.type_text(&k);
                p.wait("the help filtered", |s| s.footer.contains("match") || s.has("No"));
                let found = p.screen().body.iter().any(|l| help_names(l, &k));
                if !found {
                    missing.push(format!("{view}: {k} (footer {footer:?})\n{}", p.screen().dump()));
                }
                for _ in k.chars() {
                    p.key(Key::Backspace);
                }
                p.wait("the help's filter empty", |s| s.has("Help: type to filter"));
            }
        }
        assert!(missing.is_empty(), "keys the help does not find:\n{}", missing.join("\n"));
    }
}

/// A `bin/issei` that records its arguments (`calls/issei`), then runs
/// the real Issei.
fn recorded_issei(sc: &Sc) {
    let real = sc.path("bin/issei-real");
    std::fs::rename(sc.path("bin/issei"), &real).expect("move the real issei aside");
    sc.stand_in("issei", &format!("exec '{}' \"$@\"", real.display()));
}

scenario! {
    /// Issei's Env: a secret's value (`API_TOKEN`) is masked in its row
    /// until `Ctrl+e` reveals it, and `Ctrl+e` again hides it; no `issei`
    /// Pluck ran had it in its arguments.
    fn an_env_secret_is_masked_until_revealed_and_never_in_argv(sc) {
        sc.shop("test:\n\t@echo ok\n");
        recorded_issei(sc);
        let mut p = sc.panel();
        p.send(crate::Event::ShowIssei);
        p.wait_text("Env");
        p.select("Env");
        p.key(Key::Enter);
        for level in ["shop", "local", "api"] {
            p.wait_text(level);
            p.select(level);
            p.key(Key::Enter);
        }
        p.wait_text("API_TOKEN");
        p.wait_text("LOG_LEVEL");
        assert!(!p.screen().has(SHOP_TOKEN), "drawn in clear\n{}", p.screen().dump());
        p.select("API_TOKEN");
        p.ctrl(Key::E);
        p.wait_text(SHOP_TOKEN);
        p.ctrl(Key::E);
        p.wait("hidden again", |s| !s.has(SHOP_TOKEN));
        let calls = sc.calls("issei");
        assert!(!calls.is_empty());
        assert!(
            !calls.iter().flatten().any(|a| a.contains(SHOP_TOKEN)),
            "a secret in issei's argv: {calls:?}"
        );
    }
}

/// Yoink 2.0's contract, as Pluck's own tests have it.
const YOINK: &str = include_str!("../sources/testdata/yoink-2.0-spec.sh");
/// The GitHub login's password in that fixture.
const GH_PASSWORD: &str = "gh-Pa55w0rd!fixture";

scenario! {
    /// Passwords: a login's Password row is `••••••••` until `Ctrl+e`;
    /// the password is never drawn before, and never in yoink's argv.
    fn a_password_is_masked_until_revealed_and_never_in_argv(sc) {
        sc.install("yoink", YOINK);
        let mut p = sc.panel();
        root(&mut p);
        p.select("Passwords");
        p.key(Key::Enter);
        p.wait_text("GitHub");
        p.select("GitHub");
        p.key(Key::Enter);
        p.wait_text("Password");
        p.select("Password");
        assert!(p.screen().line("Password").is_some_and(|l| l.contains('•')), "{}", p.screen().dump());
        assert!(!p.screen().has(GH_PASSWORD), "drawn in clear\n{}", p.screen().dump());
        p.ctrl(Key::E);
        p.wait_text(GH_PASSWORD);
        p.ctrl(Key::E);
        p.wait("hidden again", |s| !s.has(GH_PASSWORD));
        let argv = sc.read("bin/argv.log");
        assert!(argv.contains("reveal"), "{argv}");
        assert!(!argv.contains(GH_PASSWORD), "the password in yoink's argv: {argv}");
    }
}
