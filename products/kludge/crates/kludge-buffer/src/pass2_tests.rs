//! Editor pass 2, buffer half: plan tests 2 (snippets), 3 (inlay hints
//! never shift columns), 5 (the vim staples) and 7 (`.editorconfig`),
//! driven through `Buffer::handle_event` the way a host drives it.
use super::*;
use crate::registers::Registers;
use edtui::clipboard::InternalClipboard;
use ratatui::{Terminal, backend::TestBackend};

fn ev(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

/// Feed keys; `<Esc>` `<CR>` `<BS>` `<Tab>` `<S-Tab>` are named keys.
fn feed(b: &mut Buffer, keys: &str) {
    let mut rest = keys;
    while !rest.is_empty() {
        let named = [
            ("<Esc>", KeyCode::Esc),
            ("<CR>", KeyCode::Enter),
            ("<BS>", KeyCode::Backspace),
            ("<Tab>", KeyCode::Tab),
            ("<S-Tab>", KeyCode::BackTab),
        ];
        if let Some((n, code)) = named.iter().find(|(n, _)| rest.starts_with(n)) {
            b.handle_event(&ev(*code));
            rest = &rest[n.len()..];
            continue;
        }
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

fn buf(text: &str, ext: &str) -> Buffer {
    let mut b = Buffer::scratch_with_text("[t]".into(), text, Some(ext.to_string()));
    b.set_registers(Registers::with_system(InternalClipboard::default()));
    b
}

fn at(b: &mut Buffer, row: usize, col: usize) {
    b.editor.cursor = Index2::new(row, col);
}

fn cur(b: &Buffer) -> (usize, usize) {
    (b.editor.cursor.row, b.editor.cursor.col)
}

fn ex(b: &mut Buffer, cmd: &str) {
    feed(b, cmd);
    feed(b, "<CR>");
}

fn status(b: &Buffer) -> String {
    b.status.as_ref().map(|s| s.0.clone()).unwrap_or_default()
}

// ---- 5. vim staples ------------------------------------------------------

#[test]
fn gv_reselects_the_last_selection() {
    let mut b = buf("one two three\nfour five\nsix", "txt");
    at(&mut b, 0, 4);
    feed(&mut b, "vjl<Esc>");
    assert!(b.editor.selection.is_none());
    feed(&mut b, "G");
    feed(&mut b, "gv");
    assert_eq!(b.editor.mode, EditorMode::Visual);
    let sel = b.editor.selection.as_ref().expect("reselected");
    assert_eq!((sel.start().row, sel.start().col), (0, 4));
    assert_eq!((sel.end().row, sel.end().col), (1, 5));
    feed(&mut b, "<Esc>");
    // Linewise too.
    feed(&mut b, "ggVj<Esc>G");
    feed(&mut b, "gv");
    assert!(b.editor.selection.as_ref().unwrap().line_mode);
}

#[test]
fn gi_inserts_where_insert_mode_was_left() {
    let mut b = buf("alpha\nbeta\ngamma", "txt");
    feed(&mut b, "jA!<Esc>");
    assert_eq!(b.text(), "alpha\nbeta!\ngamma");
    feed(&mut b, "ggG");
    feed(&mut b, "gi?<Esc>");
    assert_eq!(
        b.text(),
        "alpha\nbeta!?\ngamma",
        "gi went back to the end of `beta!`"
    );
}

#[test]
fn g_semicolon_walks_the_changelist() {
    let text: String = (0..20).map(|i| format!("line {i}\n")).collect();
    let mut b = buf(&text, "txt");
    feed(&mut b, "3GAx<Esc>");
    feed(&mut b, "10GAy<Esc>");
    feed(&mut b, "15GAz<Esc>");
    feed(&mut b, "gg");
    feed(&mut b, "g;");
    assert_eq!(b.editor.cursor.row, 14, "g; the newest change");
    feed(&mut b, "g;");
    assert_eq!(b.editor.cursor.row, 9);
    feed(&mut b, "g;");
    assert_eq!(b.editor.cursor.row, 2);
    feed(&mut b, "g;");
    assert_eq!(status(&b), "at the oldest change");
    feed(&mut b, "g,");
    assert_eq!(b.editor.cursor.row, 9);
    // A line inserted above shifts the entries.
    feed(&mut b, "ggOnew<Esc>");
    assert!(
        b.changelist().iter().any(|p| p.row == 10),
        "{:?}",
        b.changelist()
    );
}

#[test]
fn global_and_vglobal_delete_substitute_and_norm() {
    let mut b = buf("a TODO\nkeep\nb TODO\nkeep too", "txt");
    ex(&mut b, ":g/TODO/d");
    assert_eq!(b.text(), "keep\nkeep too");
    feed(&mut b, "u");
    assert_eq!(b.text(), "a TODO\nkeep\nb TODO\nkeep too", "one undo step");

    ex(&mut b, ":v/TODO/d");
    assert_eq!(b.text(), "a TODO\nb TODO");
    feed(&mut b, "u");

    ex(&mut b, ":g/TODO/s/TODO/DONE/");
    assert_eq!(b.text(), "a DONE\nkeep\nb DONE\nkeep too");
    feed(&mut b, "u");

    ex(&mut b, ":g/keep/norm A;");
    assert_eq!(b.text(), "a TODO\nkeep;\nb TODO\nkeep too;");
    feed(&mut b, "u");
    assert_eq!(
        b.text(),
        "a TODO\nkeep\nb TODO\nkeep too",
        ":g norm undoes at once"
    );

    ex(&mut b, ":g/nomatch/d");
    assert!(
        status(&b).starts_with("pattern not found"),
        "{}",
        status(&b)
    );
}

#[test]
fn norm_runs_keys_over_a_range() {
    let mut b = buf("x\ny\nz", "txt");
    ex(&mut b, ":%norm I- ");
    assert_eq!(b.text(), "- x\n- y\n- z");
    feed(&mut b, "u");
    assert_eq!(b.text(), "x\ny\nz");
    // Typed into the `:` line, `<Esc>` would be the key; run it as the
    // finished command line instead.
    let _ = b.execute_command(":2,3norm Aq<Esc>x");
    assert_eq!(b.text(), "x\ny\nz", "Aq then x: back to the text");
    let _ = b.execute_command(":2,3norm Aq");
    assert_eq!(b.text(), "x\nyq\nzq", "an insert left open ends");
    assert_eq!(b.editor.mode, EditorMode::Normal);
    feed(&mut b, "u");
    assert_eq!(b.text(), "x\ny\nz", "one undo step");
    ex(&mut b, ":norm A!");
    assert_eq!(b.text().lines().filter(|l| l.ends_with('!')).count(), 1);
}

#[test]
fn sort_variants_in_the_buffer() {
    let mut b = buf("pear\napple\nPear\napple\nfig", "txt");
    ex(&mut b, ":sort");
    assert_eq!(b.text(), "Pear\napple\napple\nfig\npear");
    feed(&mut b, "u");
    ex(&mut b, ":sort!");
    assert_eq!(b.text(), "pear\nfig\napple\napple\nPear");
    feed(&mut b, "u");
    ex(&mut b, ":sort u");
    assert_eq!(b.text(), "Pear\napple\nfig\npear");
    feed(&mut b, "u");
    let mut n = buf("v10\nv9\nv100", "txt");
    ex(&mut n, ":sort n");
    assert_eq!(n.text(), "v9\nv10\nv100");
    let mut r = buf("c\nb\na\nz", "txt");
    ex(&mut r, ":1,3sort");
    assert_eq!(r.text(), "a\nb\nc\nz");
}

#[test]
fn increment_each_number_kind_with_counts() {
    let mut b = buf("x = 41; m = 0x0f; f = 0b0011; n = -1", "txt");
    b.increment(1);
    assert_eq!(b.text(), "x = 42; m = 0x0f; f = 0b0011; n = -1");
    assert_eq!(cur(&b), (0, 5));
    feed(&mut b, "w");
    b.increment(1);
    assert!(b.text().contains("m = 0x10"), "{}", b.text());
    feed(&mut b, "w");
    // The cursor is past `0x10`: the next number is the binary one.
    b.increment(1);
    assert!(b.text().contains("f = 0b0100"), "{}", b.text());
    b.increment(-2);
    assert!(b.text().contains("f = 0b0010"), "{}", b.text());
    at(&mut b, 0, 31);
    b.increment(5);
    assert!(b.text().ends_with("n = 4"), "{}", b.text());
    feed(&mut b, "u");
    assert!(b.text().ends_with("n = -1"), "one undo step: {}", b.text());
    // A count typed before a host chord is handed over.
    feed(&mut b, "5");
    assert!(b.count_pending());
    assert_eq!(b.take_count(), Some(5));
    assert!(!b.count_pending());
}

#[test]
fn percent_jumps_between_quotes_and_brackets() {
    let mut b = buf("let s = \"a (b) c\"; f(x)", "rs");
    at(&mut b, 0, 8);
    feed(&mut b, "%");
    assert_eq!(cur(&b), (0, 16), "to the closing quote");
    feed(&mut b, "%");
    assert_eq!(cur(&b), (0, 8), "and back");
    at(&mut b, 0, 20);
    feed(&mut b, "%");
    assert_eq!(cur(&b), (0, 22), "a bracket still matches its bracket");
    let mut big = buf(&format!("{}x", "x\n".repeat(99)), "txt");
    feed(&mut big, "50%");
    assert_eq!(big.editor.cursor.row, 49, "{{n}}% goes to n percent");
}

#[test]
fn hunk_rows_are_jumped_with_bracket_c() {
    let text: String = (0..30).map(|i| format!("l{i}\n")).collect();
    let mut b = buf(&text, "txt");
    b.set_hunk_rows(vec![4, 12, 20]);
    feed(&mut b, "]c");
    assert_eq!(b.editor.cursor.row, 4);
    feed(&mut b, "]c");
    assert_eq!(b.editor.cursor.row, 12);
    feed(&mut b, "[c");
    assert_eq!(b.editor.cursor.row, 4);
    feed(&mut b, "[c");
    assert_eq!(b.editor.cursor.row, 20, "wraps");
    assert_eq!(status(&b), "hunk 3/3");
    b.set_hunk_rows(vec![]);
    feed(&mut b, "]c");
    assert_eq!(status(&b), "no git hunks");
}

#[test]
fn trim_on_save_and_editorconfig_save_rules() {
    let dir = std::env::temp_dir().join(format!("kludge-trim-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.txt");
    std::fs::write(&path, "a  \nb\t\nc").unwrap();
    let mut b = Buffer::open_plain(path.clone()).unwrap();
    b.set_registers(Registers::with_system(InternalClipboard::default()));
    ex(&mut b, ":w");
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "a  \nb\t\nc",
        "off by default"
    );
    b.set_trim_on_save(true);
    feed(&mut b, "GAd<Esc>");
    ex(&mut b, ":w");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "a\nb\ncd");
    feed(&mut b, "u");
    assert_eq!(b.text(), "a  \nb\t\ncd", "the trim undoes on its own");
    // `.editorconfig` wins: no trim, a final newline, CRLF on disk.
    b.set_editorconfig(crate::editorconfig::Props {
        trim_trailing_whitespace: Some(false),
        insert_final_newline: Some(true),
        end_of_line: Some(crate::editorconfig::Eol::CrLf),
        ..Default::default()
    });
    ex(&mut b, ":w");
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "a  \r\nb\t\r\ncd\r\n"
    );
    assert!(!b.dirty);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn editorconfig_overrides_the_indent() {
    let mut b = buf("if x {\n  y\n}", "rs");
    b.set_auto_edit(true, true);
    // Auto-detected: two spaces.
    feed(&mut b, "ggA<CR>a<Esc>");
    assert_eq!(b.text(), "if x {\n  a\n  y\n}");
    feed(&mut b, "u");
    b.set_editorconfig(crate::editorconfig::Props {
        indent_tabs: Some(true),
        ..Default::default()
    });
    feed(&mut b, "ggA<CR>a<Esc>");
    assert_eq!(b.text(), "if x {\n\ta\n  y\n}", ".editorconfig: tabs");
}

fn render(b: &mut Buffer, opts: &RenderOpts, w: u16, h: u16) -> ratatui::buffer::Buffer {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| b.render_with_opts(f, f.area(), true, opts))
        .unwrap();
    term.backend().buffer().clone()
}

fn row_text(buf: &ratatui::buffer::Buffer, y: u16) -> String {
    (0..buf.area.width)
        .map(|x| buf[(x, y)].symbol().to_string())
        .collect()
}

#[test]
fn scrolloff_keeps_rows_around_the_cursor() {
    let text: String = (0..100).map(|i| format!("row {i}\n")).collect();
    let mut b = buf(&text, "txt");
    let opts = RenderOpts {
        scrolloff: 4,
        ..RenderOpts::default()
    };
    // A 12-row pane: 9 text rows inside the border and the modeline.
    render(&mut b, &opts, 40, 12);
    for _ in 0..7 {
        feed(&mut b, "j");
        render(&mut b, &opts, 40, 12);
    }
    let top = b.editor.viewport_offset().1;
    assert_eq!(b.editor.cursor.row, 7);
    assert!(7 - top >= 4 && top + 8 - 7 >= 4, "top {top}");
    assert_eq!(
        top, 3,
        "scrolled once the cursor came within 4 rows of the bottom"
    );
    feed(&mut b, "G");
    render(&mut b, &opts, 40, 12);
    let rows = b.editor.lines.len();
    assert_eq!(
        b.editor.viewport_offset().1,
        rows - 9,
        "the end of the file may sit at the bottom"
    );
    feed(&mut b, "gg");
    render(&mut b, &opts, 40, 12);
    assert_eq!(b.editor.viewport_offset().1, 0);
}

#[test]
fn inlay_hints_draw_after_the_line_and_never_move_the_cursor() {
    let mut b = buf("let x = compute();\nlet y = 2;", "rs");
    at(&mut b, 0, 4);
    let plain = render(&mut b, &RenderOpts::default(), 50, 6);
    let p0 = b.editor.cursor_screen_position();
    b.set_inlay_hints(true);
    b.set_inlay_rows(vec![(0, 5, ": i32".into()), (1, 5, ": u8".into())]);
    let opts = RenderOpts {
        inlay_hints: true,
        ..RenderOpts::default()
    };
    let with = render(&mut b, &opts, 50, 6);
    assert_eq!(
        b.editor.cursor_screen_position(),
        p0,
        "the cursor cell is the same"
    );
    let r0 = row_text(&with, 1);
    assert!(r0.contains("let x = compute();  : i32"), "{r0}");
    assert!(row_text(&with, 2).contains("let y = 2;  : u8"));
    // The real text cells are untouched.
    for x in 1..19u16 {
        assert_eq!(with[(x, 1)].symbol(), plain[(x, 1)].symbol(), "column {x}");
    }
    // Off: gone.
    b.set_inlay_hints(false);
    let off = render(&mut b, &opts, 50, 6);
    assert!(!row_text(&off, 1).contains("i32"));
}

/// K3 6a: several end-of-line notes, one per listed row; the one-item
/// wrapper replaces them all.
#[test]
fn several_eol_notes_draw_on_their_rows() {
    let mut b = buf("def a():\n    pass\ndef b():\n    pass", "py");
    b.set_eol_notes(vec![(2, "1 note".into()), (0, "2 notes".into())]);
    let out = render(&mut b, &RenderOpts::default(), 50, 7);
    assert!(
        row_text(&out, 1).contains("def a():  2 notes"),
        "{}",
        row_text(&out, 1)
    );
    assert!(!row_text(&out, 2).contains("note"));
    assert!(
        row_text(&out, 3).contains("def b():  1 note"),
        "{}",
        row_text(&out, 3)
    );
    b.set_eol_note(Some((1, "blame".into())));
    let out = render(&mut b, &RenderOpts::default(), 50, 7);
    assert!(!row_text(&out, 1).contains("notes"));
    assert!(row_text(&out, 2).contains("pass  blame"));
    b.set_eol_note(None);
    let out = render(&mut b, &RenderOpts::default(), 50, 7);
    assert!(!row_text(&out, 2).contains("blame"));
}

#[test]
fn cursor_column_and_break_indent_render() {
    let mut b = buf(
        "short\n        a long line that will wrap around the pane edge",
        "txt",
    );
    at(&mut b, 0, 2);
    let opts = RenderOpts {
        cursor_column: true,
        break_indent: true,
        ..RenderOpts::default()
    };
    let out = render(&mut b, &opts, 32, 8);
    // Column 2 of the text (x = 3 with the border) is banded below the cursor row.
    assert_eq!(out[(3, 2)].bg, crate::decorations::CURSOR_LINE_BG);
    // The wrapped row starts at the line's indent.
    let r3 = row_text(&out, 3);
    assert!(r3.starts_with(&format!("│{}", " ".repeat(8))), "{r3:?}");
    assert!(r3[9..].trim_start().len() < r3.len(), "{r3:?}");
}

// ---- 2. snippets ------------------------------------------------------------

fn snippet_item(label: &str, body: &str) -> CompletionItem {
    CompletionItem {
        label: label.into(),
        insert_text: Some(body.into()),
        insert_text_format: Some(lsp_types::InsertTextFormat::SNIPPET),
        ..CompletionItem::default()
    }
}

#[test]
fn snippet_accept_tab_type_tab_and_final_stop() {
    let mut b = buf("fo", "rs");
    feed(&mut b, "A");
    b.accept_completion(&snippet_item("for", "for ${1:i} in ${2:iter} {\n    $0\n}"));
    assert_eq!(b.text(), "for i in iter {\n    \n}");
    assert!(b.snippet_active());
    assert_eq!(cur(&b), (0, 4), "on the first placeholder");
    feed(&mut b, "x");
    assert_eq!(
        b.text(),
        "for x in iter {\n    \n}",
        "typing replaced the placeholder"
    );
    feed(&mut b, "<Tab>");
    assert_eq!(cur(&b), (0, 9));
    feed(&mut b, "v");
    feed(&mut b, "s");
    assert_eq!(b.text(), "for x in vs {\n    \n}");
    feed(&mut b, "<S-Tab>");
    assert_eq!(cur(&b), (0, 4), "S-Tab back to $1");
    feed(&mut b, "<Tab><Tab>");
    assert_eq!(cur(&b), (1, 4), "$0 reached");
    assert!(!b.snippet_active(), "$0 ends the session");
    feed(&mut b, "body<Esc>");
    assert_eq!(b.text(), "for x in vs {\n    body\n}");
}

#[test]
fn snippet_mirrors_update_together_and_esc_ends() {
    let mut b = buf("", "rs");
    feed(&mut b, "i");
    b.accept_completion(&snippet_item("swap", "let ${1:t} = a; a = b; b = ${1:t};"));
    assert_eq!(b.text(), "let t = a; a = b; b = t;");
    feed(&mut b, "tmp");
    assert_eq!(b.text(), "let tmp = a; a = b; b = tmp;");
    feed(&mut b, "<BS>");
    assert_eq!(b.text(), "let tm = a; a = b; b = tm;");
    feed(&mut b, "<Esc>");
    assert!(!b.snippet_active());
    assert_eq!(b.editor.mode, EditorMode::Normal);
    // Choices insert the first option.
    let mut c = buf("", "rs");
    feed(&mut c, "i");
    c.accept_completion(&snippet_item("b", "let v = ${1|true,false|};$0"));
    assert_eq!(c.text(), "let v = true;");
}

/// Measurement (plan): typing key-to-frame on the 5k-line probe with the
/// Editor's render options - inlay hints (one every fourth line), the
/// diagnostic text, a blame note, scrolloff, breakindent and every
/// decoration - against the same options with pass 2's extras off. Run
/// with `cargo test --release -p kludge-buffer pass2_probe -- --ignored
/// --nocapture`.
#[test]
#[ignore]
fn pass2_probe_typing_p99() {
    use std::time::{Duration, Instant};
    let text: String = (0..715)
        .map(|i| format!("fn f{i}(x: u32) -> u32 {{\n    let y = x + {i};\n    y\n}}\n\n\n\n"))
        .collect();
    let editor_opts = |extras: bool| RenderOpts {
        whitespace: crate::decorations::WhitespaceMode::Boundary,
        indent_guides: true,
        cursor_line: true,
        trailing_whitespace: true,
        bracket_pairs: true,
        tab_width: 4,
        wrap: true,
        break_indent: extras,
        scrolloff: if extras { 4 } else { 0 },
        diagnostic_eol: extras,
        inlay_hints: extras,
        ..RenderOpts::default()
    };
    let run = |extras: bool| -> (Duration, Duration) {
        let mut b = buf(&text, "rs");
        b.set_folding(true);
        let opts = editor_opts(extras);
        if extras {
            b.set_inlay_hints(true);
            let rows = (0..5005).step_by(4).map(|r| (r, 9, ": u32".to_string())).collect();
            b.set_inlay_rows(rows);
            b.set_hunk_rows((0..5005).step_by(50).collect());
            b.set_eol_note(Some((2500, "Ada  2026-01-01  probe  0123abcd".into())));
        }
        let mut term = Terminal::new(TestBackend::new(120, 50)).unwrap();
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
                b.handle_event(&Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)));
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
        "PROBE pass2 typing 5k-line rs 120x50 editor opts: extras off p50 {:?} p99 {:?} | hints + diag text + note + so + bri on p50 {:?} p99 {:?}",
        off.0, off.1, on.0, on.1
    );
}

/// Smart case in `/` (the vendor patch): a pattern with no capital
/// matches any case (`/port` finds `PORT=`), one with a capital is exact
/// (`/Port` finds nothing here); `n` walks the case-folded set; `*` stays
/// exact (vim's smartcase leaves `*` alone).
#[test]
fn slash_search_is_smart_case() {
    let mut b = buf("HOST=x\nPORT=1\nport_two\nexport Port\n", "env");
    feed(&mut b, "/port<CR>");
    assert_eq!(cur(&b), (1, 0), "/port lands on PORT=");
    feed(&mut b, "n");
    assert_eq!(cur(&b), (2, 0));
    feed(&mut b, "n");
    assert_eq!(cur(&b), (3, 2), "exPORT: inside a word too");
    feed(&mut b, "n");
    assert_eq!(cur(&b), (3, 7));
    feed(&mut b, "n");
    assert_eq!(cur(&b), (1, 0), "wraps");
    feed(&mut b, "N");
    assert_eq!(cur(&b), (3, 7));
    at(&mut b, 0, 0);
    feed(&mut b, "/Port<CR>");
    assert_eq!(cur(&b), (3, 7), "a capital: exact");
    at(&mut b, 0, 0);
    feed(&mut b, "/PORT<CR>");
    assert_eq!(cur(&b), (1, 0));
    // Shift+letter is text in the prompt (the terminal sends capitals
    // with Shift; edtui dropped them, so `/PORT` typed nothing).
    assert_eq!(b.editor.search_pattern(), "PORT");
    // `?` too.
    at(&mut b, 3, 0);
    feed(&mut b, "?host<CR>");
    assert_eq!(cur(&b), (0, 0));
    // `*` on `port` (row 2's `port_two` is one word): exact, so `PORT`
    // and `Port` are not hits.
    let mut b = buf("port x\nPORT\nport\n", "txt");
    feed(&mut b, "*");
    assert_eq!(cur(&b), (2, 0), "* skips PORT");
}
