//! Plan tests 1-6 and the buffer half of 9 (editor daily-driver pass),
//! driven through `Buffer::handle_event` the way a host drives it.
use super::*;
use crate::registers::Registers;
use edtui::clipboard::InternalClipboard;

fn ev(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

/// Feed keys; `<Esc>` `<CR>` `<BS>` are the named keys.
fn feed(b: &mut Buffer, keys: &str) {
    let mut rest = keys;
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix("<Esc>") {
            b.handle_event(&ev(KeyCode::Esc));
            rest = r;
        } else if let Some(r) = rest.strip_prefix("<CR>") {
            b.handle_event(&ev(KeyCode::Enter));
            rest = r;
        } else if let Some(r) = rest.strip_prefix("<BS>") {
            b.handle_event(&ev(KeyCode::Backspace));
            rest = r;
        } else {
            let c = rest.chars().next().unwrap();
            let m = if c.is_uppercase() {
                KeyModifiers::SHIFT
            } else {
                KeyModifiers::NONE
            };
            b.handle_event(&Event::Key(KeyEvent::new(KeyCode::Char(c), m)));
            rest = &rest[c.len_utf8()..];
        }
    }
}

/// A buffer for `ext` with auto-indent / pairs on and an in-memory
/// "system clipboard" behind its registers.
fn buf(text: &str, ext: &str) -> Buffer {
    let mut b = Buffer::scratch_with_text("[t]".into(), text, Some(ext.to_string()));
    b.set_registers(Registers::with_system(InternalClipboard::default()));
    b.set_auto_edit(true, true);
    b
}

fn at(b: &mut Buffer, row: usize, col: usize) {
    b.editor.cursor = Index2::new(row, col);
}

fn cur(b: &Buffer) -> (usize, usize) {
    (b.editor.cursor.row, b.editor.cursor.col)
}

// ---- 1. auto-indent ---------------------------------------------------

#[test]
fn enter_indents_after_an_opener_and_splits_pairs() {
    let mut b = buf("fn f() {", "rs");
    feed(&mut b, "A<CR>x<Esc>");
    assert_eq!(b.text(), "fn f() {\n    x");

    let mut b = buf("fn f() {}", "rs");
    feed(&mut b, "$i<CR>");
    assert_eq!(b.text(), "fn f() {\n    \n}");
    assert_eq!(cur(&b), (1, 4));
    feed(&mut b, "y<Esc>");
    assert_eq!(b.text(), "fn f() {\n    y\n}");

    let mut b = buf("def f():", "py");
    feed(&mut b, "A<CR>pass<Esc>");
    assert_eq!(b.text(), "def f():\n    pass");
}

#[test]
fn tab_files_keep_tabs_and_o_follows() {
    let mut b = buf("if (a) {\n\tx;\n}", "c");
    feed(&mut b, "jA<CR>y;<Esc>");
    assert_eq!(b.text(), "if (a) {\n\tx;\n\ty;\n}");
    feed(&mut b, "ggA<CR>z<Esc>");
    assert_eq!(b.text(), "if (a) {\n\tz\n\tx;\n\ty;\n}");

    let mut b = buf("fn f() {\n}", "rs");
    feed(&mut b, "ox<Esc>");
    assert_eq!(b.text(), "fn f() {\n    x\n}");
    feed(&mut b, "GOy<Esc>");
    assert_eq!(b.text(), "fn f() {\n    x\n    y\n}");
}

#[test]
fn auto_indent_off_switch_is_honoured() {
    let mut b = buf("fn f() {", "rs");
    b.set_auto_edit(false, false);
    feed(&mut b, "A<CR>x<Esc>");
    assert_eq!(b.text(), "fn f() {\nx");
    feed(&mut b, "ox(<Esc>");
    assert_eq!(b.text(), "fn f() {\nx\nx(", "pairs off too");
}

// ---- 2. auto-pairs ------------------------------------------------------

#[test]
fn pairs_insert_step_over_and_backspace() {
    for (o, c) in [('(', ')'), ('[', ']'), ('{', '}'), ('"', '"'), ('`', '`')] {
        let mut b = buf("", "rs");
        feed(&mut b, &format!("i{o}"));
        assert_eq!(b.text(), format!("{o}{c}"), "{o} pairs");
        feed(&mut b, &format!("a{c}!<Esc>"));
        assert_eq!(b.text(), format!("{o}a{c}!"), "{c} steps over its twin");
        let mut b = buf("", "rs");
        feed(&mut b, &format!("i{o}<BS><Esc>"));
        assert_eq!(b.text(), "", "{o}: backspace removes the empty pair");
    }
    // A closer that wasn't auto-inserted is typed.
    let mut b = buf(")", "rs");
    feed(&mut b, "i)<Esc>");
    assert_eq!(b.text(), "))");
    // Before a word, no pair.
    let mut b = buf("x", "rs");
    feed(&mut b, "i(<Esc>");
    assert_eq!(b.text(), "(x");
}

#[test]
fn quotes_apostrophes_lifetimes_and_markdown() {
    let mut b = buf("it", "txt");
    feed(&mut b, "A's<Esc>");
    assert_eq!(b.text(), "it's");
    let mut b = buf("", "rs");
    feed(&mut b, "i&'a<Esc>");
    assert_eq!(b.text(), "&'a", "Rust lifetimes don't pair");
    let mut b = buf("", "md");
    feed(&mut b, "i(\"<Esc>");
    assert_eq!(
        b.text(),
        "(\"",
        "Markdown prose pairs nothing but backticks"
    );
    let mut b = buf("", "md");
    feed(&mut b, "i`<Esc>");
    assert_eq!(b.text(), "``");
}

// ---- 3. comments ----------------------------------------------------------

#[test]
fn gcc_and_gc_motion_per_language() {
    let mut b = buf("fn a() {\n    x;\n}", "rs");
    feed(&mut b, "gcc");
    assert_eq!(b.text(), "// fn a() {\n    x;\n}");
    feed(&mut b, "gcc");
    assert_eq!(b.text(), "fn a() {\n    x;\n}", "toggles back");
    feed(&mut b, "gc2j");
    assert_eq!(b.text(), "// fn a() {\n//     x;\n// }");
    feed(&mut b, "u");
    assert_eq!(b.text(), "fn a() {\n    x;\n}", "one undo step");

    for (ext, lead) in [("py", "#"), ("toml", "#"), ("lua", "--")] {
        let mut b = buf("a\nb\nc\nd", ext);
        feed(&mut b, "gc3j");
        assert_eq!(
            b.text(),
            format!("{lead} a\n{lead} b\n{lead} c\n{lead} d"),
            "{ext}"
        );
    }
    let mut b = buf("  <p>x</p>", "html");
    feed(&mut b, "gcc");
    assert_eq!(b.text(), "  <!-- <p>x</p> -->");
}

/// Every comment form the help lists, per language the owner edits:
/// `gcc`, `3gcc`, `gcip`, `gcG`, `Vjgc`, and `gcc` on a commented line.
#[test]
fn every_comment_form_per_language() {
    let src = "a\n  b\nc\n\nd";
    for (ext, l) in [
        ("py", "#"),
        ("sh", "#"),
        ("rs", "//"),
        ("js", "//"),
        ("yaml", "#"),
        ("toml", "#"),
    ] {
        let case = |keys: &str, want: String| {
            let mut b = buf(src, ext);
            feed(&mut b, keys);
            assert_eq!(b.text(), want, "{ext}: {keys}");
            assert!(
                b.status.is_none(),
                "{ext}: {keys}: {:?}",
                b.status.as_ref().map(|s| &s.0)
            );
        };
        case("gcc", format!("{l} a\n  b\nc\n\nd"));
        case("3gcc", format!("{l} a\n{l}   b\n{l} c\n\nd"));
        case("gcip", format!("{l} a\n{l}   b\n{l} c\n\nd"));
        case("gcG", format!("{l} a\n{l}   b\n{l} c\n\n{l} d"));
        case("jVjgc", format!("a\n{l}   b\n{l} c\n\nd"));
        case("gcGgcG", src.to_string());
        let mut b = buf(&format!("{l} a\n{l} b"), ext);
        feed(&mut b, "gcj");
        assert_eq!(b.text(), "a\nb", "{ext}: uncomment");
    }
}

/// Files whose name, not their extension, says the language.
#[test]
fn gcc_by_file_name() {
    for (name, want) in [
        ("Jenkinsfile", "// x"),
        ("Dockerfile", "# x"),
        ("Containerfile", "# x"),
        ("Makefile", "# x"),
        (".env.local", "# x"),
        (".gitignore", "# x"),
        ("build.gradle", "// x"),
        ("a.groovy", "// x"),
        ("a.ps1", "# x"),
    ] {
        let p = std::path::Path::new(name);
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_lowercase);
        let mut b = Buffer::scratch_with_text("[t]".into(), "x", ext);
        b.path = p.to_path_buf();
        feed(&mut b, "gcc");
        assert_eq!(
            b.text(),
            want,
            "{name}: {:?}",
            b.status.as_ref().map(|s| &s.0)
        );
    }
}

#[test]
fn gcc_without_a_syntax_names_the_file() {
    let mut b = Buffer::scratch_with_text("[t]".into(), "x", Some("zzz".into()));
    b.path = std::path::PathBuf::from("/tmp/foo.zzz");
    feed(&mut b, "gcc");
    assert_eq!(b.text(), "x");
    assert_eq!(
        b.status.as_ref().map(|s| s.0.as_str()),
        Some("no comment syntax for foo.zzz")
    );
}

/// The message stays on screen when the modeline's path is long (under
/// the daemon it is often absolute): the path gives way from the left.
#[test]
fn the_comment_status_survives_a_long_path_in_a_narrow_pane() {
    use ratatui::{Terminal, backend::TestBackend};
    let mut b = Buffer::scratch_with_text("[t]".into(), "x", Some("zzz".into()));
    b.path = std::path::PathBuf::from(
        "/Users/someone/work/a-long-project-name/src/package/module/foo.zzz",
    );
    feed(&mut b, "gcc");
    let mut term = Terminal::new(TestBackend::new(70, 6)).unwrap();
    term.draw(|f| {
        let a = f.area();
        b.render_with_focus(f, a, true);
    })
    .unwrap();
    let screen = term.backend().buffer().clone();
    let rows: Vec<String> = (0..screen.area.height)
        .map(|y| {
            (0..screen.area.width)
                .map(|x| screen[(x, y)].symbol())
                .collect()
        })
        .collect();
    let modeline = rows
        .iter()
        .find(|r| r.contains("NORMAL"))
        .expect("modeline");
    assert!(
        modeline.contains("no comment syntax for foo.zzz"),
        "{modeline}"
    );
    assert!(
        modeline.contains("...") && modeline.contains("foo.zzz  1:1"),
        "{modeline}"
    );

    // A short path is left alone.
    assert_eq!(
        fit_modeline(
            Line::from(vec![Span::raw("a"), Span::raw(" "), Span::raw("p/q.rs")]),
            80
        )
        .spans[2]
            .content,
        "p/q.rs"
    );
}

#[test]
fn visual_gc_mixed_ranges_and_indent() {
    let mut b = buf("# a\nb", "py");
    feed(&mut b, "Vjgc");
    assert_eq!(b.text(), "# # a\n# b", "mixed range: comment all");
    feed(&mut b, "ggVjgc");
    assert_eq!(b.text(), "# a\nb", "all commented: uncomment");
    let mut b = buf("    a\n\n      b", "rs");
    feed(&mut b, "gcG");
    assert_eq!(
        b.text(),
        "    // a\n\n    //   b",
        "min indent, blank lines kept"
    );
}

// ---- 4. surround ------------------------------------------------------------

#[test]
fn surround_add_change_delete_with_single_undo() {
    let cases: &[(&str, usize, &str, &str)] = &[
        ("say hi now", 4, "ysiw)", "say (hi) now"),
        ("say hi now", 4, "ysiw(", "say ( hi ) now"),
        ("x \"a\" y", 3, "cs\"'", "x 'a' y"),
        ("f(a)", 2, "ds(", "fa"),
        ("<div>x</div>", 5, "cst<p>", "<p>x</p>"),
        ("say hi", 4, "viwS\"", "say \"hi\""),
        ("hi", 0, "yss]", "[hi]"),
        ("hi", 0, "ysiwtem>", "<em>hi</em>"),
    ];
    for (text, col, keys, want) in cases {
        let mut b = buf(text, "html");
        at(&mut b, 0, *col);
        feed(&mut b, keys);
        assert_eq!(b.text(), *want, "{keys} on {text}");
        feed(&mut b, "u");
        assert_eq!(b.text(), *text, "{keys} undoes in one step");
    }
}

// ---- 5. text objects ----------------------------------------------------------

#[test]
fn new_text_objects_with_operators() {
    let mut b = buf("a\nb\n\nc", "txt");
    feed(&mut b, "dip");
    assert_eq!(b.text(), "\nc");

    let mut b = buf("<div><p>hi <b>x</b></p></div>", "html");
    at(&mut b, 0, 9);
    feed(&mut b, "citX<Esc>");
    assert_eq!(b.text(), "<div><p>X</p></div>");

    let mut b = buf("f(a, b, c)", "rs");
    at(&mut b, 0, 5);
    feed(&mut b, "daa");
    assert_eq!(b.text(), "f(a, c)");

    let reg = Registers::with_system(InternalClipboard::default());
    let mut b = buf("x `code` y", "md");
    b.set_registers(reg.clone());
    at(&mut b, 0, 4);
    feed(&mut b, "yi`");
    assert_eq!(reg.get(None), "code");

    let mut b = buf("v <a> w", "txt");
    at(&mut b, 0, 3);
    feed(&mut b, "di<");
    assert_eq!(b.text(), "v <> w", "i< is edtui's, still there");

    let mut b = buf("p\nq\n\nr", "txt");
    feed(&mut b, "vipd");
    assert_eq!(b.text(), "\nr", "visual ip");
}

// ---- 6. :s ----------------------------------------------------------------

#[test]
fn substitute_forms_and_captures() {
    let mut b = buf("foo foo\nfoo", "txt");
    feed(&mut b, ":s/foo/x/<CR>");
    assert_eq!(b.text(), "x foo\nfoo");
    feed(&mut b, ":s/foo/x/g<CR>");
    assert_eq!(b.text(), "x x\nfoo");
    feed(&mut b, "u");
    assert_eq!(b.text(), "x foo\nfoo", "one undo step");
    feed(&mut b, ":%s/(\\w+) (\\w+)/\\2 \\1/<CR>");
    assert_eq!(b.text(), "foo x\nfoo");

    let mut b = buf("a\nb\nc\nd", "txt");
    feed(&mut b, "jVj:s/$/;/<CR>");
    assert_eq!(b.text(), "a\nb;\nc;\nd", "'<,'> from visual mode");
    feed(&mut b, ":1,2s/^/> /<CR>");
    assert_eq!(b.text(), "> a\n> b;\nc;\nd");
    feed(&mut b, ":%s/[a-d]/[&]/gi<CR>");
    assert_eq!(b.text(), "> [a]\n> [b];\n[c];\n[d]");
}

#[test]
fn substitute_confirm_asks_per_match() {
    let mut b = buf("a a a a", "txt");
    feed(&mut b, ":%s/a/b/gc<CR>");
    assert!(
        b.status
            .as_ref()
            .is_some_and(|s| s.0.contains("(y/n/a/q/l)"))
    );
    assert_eq!(b.text(), "a a a a", "nothing changes while asking");
    feed(&mut b, "yn");
    assert_eq!(cur(&b), (0, 4), "the cursor sits on the match asked about");
    feed(&mut b, "l");
    assert_eq!(b.text(), "b a b a");
    let mut b = buf("a a a", "txt");
    feed(&mut b, ":%s/a/b/gc<CR>na");
    assert_eq!(b.text(), "a b b");
    let mut b = buf("a a", "txt");
    feed(&mut b, ":%s/a/b/gc<CR>q");
    assert_eq!(b.text(), "a a");
}

fn ten_thousand_foo_lines() -> String {
    (0..10_000)
        .map(|i| format!("let foo_{i} = foo + {i};\n"))
        .collect()
}

#[test]
fn percent_s_on_ten_thousand_lines() {
    let mut b = buf(&ten_thousand_foo_lines(), "rs");
    feed(&mut b, ":%s/foo/bar/g<CR>");
    assert!(b.text().starts_with("let bar_0 = bar + 0;"));
    assert!(b.text().contains("let bar_9999 = bar + 9999;"));
    assert!(!b.text().contains("foo"));
}

/// PROBE (not a gate): `:%s/foo/bar/g` over 10k lines, one run; the
/// plan's bar is 50 ms in an optimised build.
#[test]
#[ignore]
fn probe_percent_s_on_ten_thousand_lines() {
    let mut b = buf(&ten_thousand_foo_lines(), "rs");
    let t = std::time::Instant::now();
    feed(&mut b, ":%s/foo/bar/g<CR>");
    let took = t.elapsed();
    assert!(b.text().starts_with("let bar_0 = bar + 0;"));
    println!("PROBE :%s 10k lines: {took:?} (bar 50 ms release)");
}

// ---- 9. jumps, marks, registers, macros, block ------------------------------

#[test]
fn jumps_are_reported_and_quote_quote_returns() {
    let text: String = (0..50).map(|i| format!("l{i}\n")).collect();
    let mut b = buf(&text, "txt");
    at(&mut b, 5, 0);
    feed(&mut b, "G");
    assert_eq!(b.take_jumps(), vec![Index2::new(5, 0)]);
    feed(&mut b, "''");
    assert_eq!(cur(&b).0, 5, "'' goes back");
    feed(&mut b, "''");
    assert_eq!(cur(&b).0, 50, "and forth");
    assert_eq!(b.take_jumps().len(), 2, "each '' is a jump too");
    feed(&mut b, "j");
    assert!(b.take_jumps().is_empty(), "j is no jump");
    feed(&mut b, ":10<CR>");
    assert_eq!(b.take_jumps().len(), 1, ":N is a jump");
    feed(&mut b, "/l3<CR>");
    assert_eq!(b.take_jumps().len(), 1, "a search is a jump");
}

#[test]
fn local_marks_and_global_mark_requests() {
    let mut b = buf("aaa\n  bbb\nccc", "txt");
    at(&mut b, 1, 4);
    feed(&mut b, "mxgg");
    feed(&mut b, "'x");
    assert_eq!(cur(&b), (1, 2), "'x: the line's first non-blank");
    feed(&mut b, "gg`x");
    assert_eq!(cur(&b), (1, 4), "`x: exact");
    feed(&mut b, "ggOnew<Esc>`x");
    assert_eq!(cur(&b), (2, 4), "marks follow inserted lines");
    feed(&mut b, "mA'B");
    assert_eq!(
        b.take_mark_requests(),
        vec![
            crate::marks::MarkRequest::Set {
                mark: 'A',
                row: 2,
                col: 4
            },
            crate::marks::MarkRequest::Jump {
                mark: 'B',
                exact: false
            },
        ]
    );
}

#[test]
fn registers_named_append_yank_and_blackhole() {
    let reg = Registers::with_system(InternalClipboard::default());
    let mut b = buf("one\ntwo\nthree", "txt");
    b.set_registers(reg.clone());
    feed(&mut b, "\"ayy");
    assert_eq!(reg.get(Some('a')), "\none");
    feed(&mut b, "j\"Ayy");
    assert_eq!(reg.get(Some('a')), "\none\ntwo");
    feed(&mut b, "G\"_dd");
    assert_eq!(b.text(), "one\ntwo");
    assert_eq!(
        reg.get(None),
        "\none\ntwo",
        "the blackhole left the clipboard"
    );
    feed(&mut b, "ggyy");
    feed(&mut b, "jdd");
    assert_eq!(reg.get(Some('0')), "\none", "\"0 keeps the last yank");
    feed(&mut b, "\"0p");
    assert_eq!(b.text(), "one\none");
    feed(&mut b, "\"ap");
    assert_eq!(
        b.text(),
        "one\none\ntwo\none",
        "a linewise put goes below the cursor row"
    );
    feed(&mut b, ":reg<CR>");
    let s = b.status.clone().unwrap().0;
    assert!(
        s.contains("\"0 ^Jone") && s.contains("\"a ^Jone^Jtwo"),
        "{s}"
    );
}

#[test]
fn macros_record_and_replay_with_a_count() {
    let mut b = buf("1\n2\n3\n4\n5", "txt");
    feed(&mut b, "qaA!<Esc>jq");
    assert_eq!(b.recording_macro(), None);
    assert_eq!(b.text(), "1!\n2\n3\n4\n5");
    feed(&mut b, "2@a");
    assert_eq!(b.text(), "1!\n2!\n3!\n4\n5");
    feed(&mut b, "@@");
    assert_eq!(b.text(), "1!\n2!\n3!\n4!\n5");
    feed(&mut b, "qb");
    assert_eq!(b.recording_macro(), Some('b'));
    feed(&mut b, "q");
    assert!(b.registers().listing().contains("\"a A!<Esc>j"));
}

#[test]
fn block_insert_append_delete_and_dollar() {
    let mut b = buf("abc\ndef\nghi", "txt");
    b.start_block();
    feed(&mut b, "jjIX<Esc>");
    assert_eq!(b.text(), "Xabc\nXdef\nXghi");
    feed(&mut b, "u");
    assert_eq!(b.text(), "abc\ndef\nghi", "one undo step");

    let mut b = buf("abc\nd\nghi", "txt");
    at(&mut b, 0, 1);
    b.start_block();
    feed(&mut b, "jjA|<Esc>");
    assert_eq!(b.text(), "ab|c\nd |\ngh|i", "A pads short rows");

    let mut b = buf("abcd\nefgh", "txt");
    at(&mut b, 0, 1);
    b.start_block();
    feed(&mut b, "jld");
    assert_eq!(b.text(), "ad\neh");

    let mut b = buf("ab\ncdef", "txt");
    b.start_block();
    feed(&mut b, "j$A;<Esc>");
    assert_eq!(b.text(), "ab;\ncdef;", "$A appends at each end");

    let mut b = buf("abc\ndef", "txt");
    at(&mut b, 0, 1);
    b.start_block();
    feed(&mut b, "j$d");
    assert_eq!(b.text(), "a\nd", "$ then d to each end");
}

/// Probe: keystroke -> frame while typing on a 5k-line Rust file, with
/// auto-indent / auto-pairs off and on (they run only on insert keys).
/// `#[ignore]`d; run in release: `CARGO_TARGET_DIR=target/probe cargo
/// test --release -p kludge-buffer auto_edit_probe -- --ignored --nocapture`.
#[test]
#[ignore]
fn auto_edit_probe_typing_p99() {
    use ratatui::{Terminal, backend::TestBackend};
    use std::time::{Duration, Instant};
    let text: String = (0..715)
        .map(|i| format!("fn f{i}(x: u32) -> u32 {{\n    let y = x + {i};\n    y\n}}\n\n\n\n"))
        .collect();
    let run = |auto: bool| -> (Duration, Duration) {
        let mut b = buf(&text, "rs");
        b.set_auto_edit(auto, auto);
        let mut term = Terminal::new(TestBackend::new(120, 50)).unwrap();
        let opts = crate::decorations::RenderOpts::default();
        let mut draw = |b: &mut Buffer| {
            term.draw(|f| {
                let a = f.area();
                b.render_with_opts(f, a, true, &opts);
            })
            .unwrap();
        };
        feed(&mut b, "2500Go");
        draw(&mut b);
        let mut times = Vec::new();
        for _ in 0..40 {
            for c in "if (a + b) { call(\"x\"); }".chars() {
                let t = Instant::now();
                b.handle_event(&Event::Key(KeyEvent::new(
                    KeyCode::Char(c),
                    KeyModifiers::NONE,
                )));
                draw(&mut b);
                times.push(t.elapsed());
            }
            let t = Instant::now();
            b.handle_event(&ev(KeyCode::Enter));
            draw(&mut b);
            times.push(t.elapsed());
        }
        times.sort();
        let p = |q: f64| times[((times.len() as f64 - 1.0) * q).round() as usize];
        (p(0.5), p(0.99))
    };
    let off = run(false);
    let on = run(true);
    println!(
        "PROBE typing 5k-line rs 120x50: auto off p50 {:?} p99 {:?} | auto on p50 {:?} p99 {:?}",
        off.0, off.1, on.0, on.1
    );
}

// ---- 5.13: case operators, the go-to keys, gf / gx --------------------

/// `gu` / `gU` / `g~` with motions, objects, counts and the doubled
/// forms; each one undo step; `.` repeats it.
#[test]
fn case_operators_motions_counts_undo_and_dot() {
    let mut b = buf("hello world foo\nSecond Line\nthird", "txt");
    feed(&mut b, "gUiw");
    assert_eq!(b.text(), "HELLO world foo\nSecond Line\nthird");
    assert_eq!(cur(&b), (0, 0));
    feed(&mut b, "w.");
    assert_eq!(
        b.text(),
        "HELLO WORLD foo\nSecond Line\nthird",
        ". repeats gUiw"
    );
    feed(&mut b, "u");
    assert_eq!(
        b.text(),
        "HELLO world foo\nSecond Line\nthird",
        "one undo step"
    );
    feed(&mut b, "0gu2w");
    assert_eq!(b.text(), "hello world foo\nSecond Line\nthird");
    feed(&mut b, "j2g~~");
    assert_eq!(b.text(), "hello world foo\nsECOND lINE\nTHIRD");
    feed(&mut b, "u");
    assert_eq!(
        b.text(),
        "hello world foo\nSecond Line\nthird",
        "2g~~ undoes at once"
    );
    feed(&mut b, "gUU");
    assert_eq!(b.text(), "hello world foo\nSECOND LINE\nthird");
    feed(&mut b, "gugu");
    assert_eq!(b.text(), "hello world foo\nsecond line\nthird");
    feed(&mut b, "gg3gUU");
    assert_eq!(b.text(), "HELLO WORLD FOO\nSECOND LINE\nTHIRD");
    feed(&mut b, "u");
    assert_eq!(b.text(), "hello world foo\nsecond line\nthird");
    feed(&mut b, "$g~b");
    assert_eq!(
        b.text(),
        "hello world FOo\nsecond line\nthird",
        "g~b is exclusive"
    );
}

/// Visual `u` / `U` / `~` (and `gU` there), charwise and linewise.
#[test]
fn visual_case_keys() {
    let mut b = buf("abc def\nghi", "txt");
    feed(&mut b, "veU");
    assert_eq!(b.text(), "ABC def\nghi");
    assert!(b.is_normal_mode(), "back to normal");
    feed(&mut b, "Vj~");
    assert_eq!(b.text(), "abc DEF\nGHI");
    feed(&mut b, "u");
    assert_eq!(b.text(), "ABC def\nghi", "one undo step");
    feed(&mut b, "gg0wvegU");
    assert_eq!(b.text(), "ABC DEF\nghi");
    feed(&mut b, "0vlu");
    assert_eq!(b.text(), "abC DEF\nghi");
}

/// A read-only viewer: the case keys change nothing.
#[test]
fn case_keys_do_nothing_in_a_viewer() {
    let mut b = Buffer::readonly("[v]".into(), "abc def", None);
    feed(&mut b, "gUiwveU<Esc>g~~");
    assert_eq!(b.text(), "abc def");
}

/// `gd` / `gD` / `gy` with no LSP for the buffer: the status says so at
/// once and the next poll hands the host an answer with the word, so it
/// can look elsewhere - never silence. `gf` / `gx` leave a request.
#[test]
fn goto_keys_without_a_server_answer_on_the_next_poll() {
    let mut b = buf(
        "x = target()\nsee docs/a.md:3 and https://example.com/x.",
        "py",
    );
    feed(&mut b, "4l");
    for (keys, kind) in [
        ("gd", kludge_lsp::Goto::Definition),
        ("gD", kludge_lsp::Goto::Declaration),
        ("gy", kludge_lsp::Goto::TypeDefinition),
    ] {
        feed(&mut b, keys);
        let label = kind.label();
        assert_eq!(
            b.status.as_ref().map(|s| s.0.clone()),
            Some(format!("{label}: no language server for this file"))
        );
        let got = b.poll_lsp_requests();
        assert_eq!(got.len(), 1, "{keys}");
        match &got[0] {
            LspAnswer::Goto {
                kind: k,
                word,
                result,
            } => {
                assert_eq!(*k, kind);
                assert_eq!(word, "target");
                assert_eq!(
                    result,
                    &GotoResult::Nothing("no language server for this file".into())
                );
            }
            other => panic!("{other:?}"),
        }
        assert!(b.poll_lsp_requests().is_empty(), "once");
    }
    feed(&mut b, "j4lgf");
    assert_eq!(
        b.take_host_request(),
        Some(HostRequest::OpenFile(crate::goto::FileTarget {
            path: "docs/a.md".into(),
            line: Some(3),
            col: None
        }))
    );
    assert_eq!(b.take_host_request(), None);
    feed(&mut b, "$gx");
    assert_eq!(
        b.take_host_request(),
        Some(HostRequest::OpenUrl("https://example.com/x".into()))
    );
    feed(&mut b, "0gx");
    assert_eq!(b.take_host_request(), None);
    assert_eq!(
        b.status.as_ref().map(|s| s.0.as_str()),
        Some("gx: no URL under the cursor")
    );
    // Visual `gd` cancels: nothing asked, the selection stays.
    feed(&mut b, "vlgd");
    assert!(b.poll_lsp_requests().is_empty());
    assert!(matches!(b.editor.mode, EditorMode::Visual));
    assert_eq!(
        b.text(),
        "x = target()\nsee docs/a.md:3 and https://example.com/x."
    );
}
