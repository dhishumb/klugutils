//! "Every editable buffer is a full vim buffer" - the enforcement.
//!
//! One row per way a host builds its `Buffer` (the Editor's files and
//! scratches, the Files inline edit, the Git commit / PR editors, the
//! host-persisted editors of Notes / HTTP / Settings / DB), one column per
//! vim basic (`%` on brackets and quotes, auto-pairs by syntax,
//! auto-indent, surround, text objects, `>` `<` `=` `gq` `J` `gJ`, `.`,
//! `u` / `U`). Every cell runs the keys against a buffer built exactly the
//! way that host builds it and checks the result, so a host constructor
//! that loses a feature fails here.

use crate::Buffer;
use crate::registers::Registers;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use edtui::clipboard::InternalClipboard;
use edtui::{EditorMode, Index2};
use std::path::PathBuf;

/// How one host builds its buffer.
#[derive(Clone, Copy, Debug)]
enum Host {
    /// The Editor tab: `Buffer::open_with` over a file.
    EditorFile,
    /// The Editor's `:enew` / `TabAction::OpenScratch`.
    EditorScratch,
    /// The Files tab's inline edit: `Buffer::open` with the shared docs.
    FilesInline,
    /// The Git tab's commit / PR body: `Buffer::open_plain`.
    GitBody,
    /// Notes, the HTTP body / script / settings editors, the Settings raw
    /// modes, the DB row editor: `Buffer::scratch_host_persisted`, then
    /// `syntax_ext`.
    Persisted,
}

const HOSTS: &[Host] = &[
    Host::EditorFile,
    Host::EditorScratch,
    Host::FilesInline,
    Host::GitBody,
    Host::Persisted,
];

struct Env {
    lsp: kludge_lsp::LspManager,
    dir: PathBuf,
    _rt: tokio::runtime::Runtime,
}

fn env() -> Env {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut lsp = kludge_lsp::LspManager::new(rt.handle().clone());
    // No real language server in a unit test.
    lsp.set_spec_override(Some(kludge_lsp::ServerSpec {
        language_id: "none",
        program: "kludge-no-such-language-server",
        args: &[],
        root_markers: &[],
    }));
    let dir = std::env::temp_dir().join(format!("kludge-host-vim-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Env { lsp, dir, _rt: rt }
}

fn build(e: &Env, host: Host, n: usize, text: &str, ext: &str) -> Buffer {
    let path = e.dir.join(format!("case{n}-{host:?}.{ext}"));
    let mut b = match host {
        Host::EditorFile => {
            std::fs::write(&path, text).unwrap();
            Buffer::open_with(&e.lsp, path, None, &crate::OpenOpts::default()).unwrap()
        }
        Host::EditorScratch => {
            Buffer::scratch_with_text("[scratch]".into(), text, Some(ext.to_string()))
        }
        Host::FilesInline => {
            std::fs::write(&path, text).unwrap();
            Buffer::open(&e.lsp, path, Some(crate::new_shared_docs())).unwrap()
        }
        Host::GitBody => {
            std::fs::write(&path, text).unwrap();
            Buffer::open_plain(path).unwrap()
        }
        Host::Persisted => {
            let mut b = Buffer::scratch_host_persisted("[note]".into(), text.to_string());
            b.syntax_ext = Some(ext.to_string());
            b
        }
    };
    b.set_registers(Registers::with_system(InternalClipboard::default()));
    b
}

fn ev(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

/// `<Esc>` `<CR>` are named keys; everything else is typed.
fn feed(b: &mut Buffer, keys: &str) {
    let mut rest = keys;
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix("<Esc>") {
            b.handle_event(&ev(KeyCode::Esc));
            rest = r;
        } else if let Some(r) = rest.strip_prefix("<CR>") {
            b.handle_event(&ev(KeyCode::Enter));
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

/// One vim basic: start text and syntax, the cursor, the keys, and what
/// must come out (text, and the cursor when it matters).
struct Case {
    what: &'static str,
    text: &'static str,
    ext: &'static str,
    at: (usize, usize),
    keys: &'static str,
    want: &'static str,
    cursor: Option<(usize, usize)>,
}

const fn case(
    what: &'static str,
    text: &'static str,
    ext: &'static str,
    at: (usize, usize),
    keys: &'static str,
    want: &'static str,
) -> Case {
    Case {
        what,
        text,
        ext,
        at,
        keys,
        want,
        cursor: None,
    }
}

const fn moves(
    what: &'static str,
    text: &'static str,
    at: (usize, usize),
    keys: &'static str,
    cursor: (usize, usize),
) -> Case {
    Case {
        what,
        text,
        ext: "txt",
        at,
        keys,
        want: text,
        cursor: Some(cursor),
    }
}

const LONG: &str = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau";

fn cases() -> Vec<Case> {
    vec![
        // `%`
        moves("% on a bracket", "f(a, [b])", (0, 1), "%", (0, 8)),
        moves("% from before a bracket", "f(a, [b])", (0, 0), "%", (0, 8)),
        moves("% on a quote", "x = \"a b\";", (0, 4), "%", (0, 8)),
        moves(
            "% back to the opening quote",
            "x = \"a b\";",
            (0, 8),
            "%",
            (0, 4),
        ),
        // Auto-pairs, by the host's declared syntax.
        case(
            "pairs in JSON",
            "",
            "json",
            (0, 0),
            "i{\"a\": [1<Esc>",
            "{\"a\": [1]}",
        ),
        case("pairs in JS", "", "js", (0, 0), "if(x<Esc>", "f(x)"),
        case(
            "pairs in Python",
            "",
            "py",
            (0, 0),
            "iprint('hi<Esc>",
            "print('hi')",
        ),
        case(
            "pairs in TOML",
            "",
            "toml",
            (0, 0),
            "ia = [\"x<Esc>",
            "a = [\"x\"]",
        ),
        case("pairs in YAML", "", "yaml", (0, 0), "ia: [b<Esc>", "a: [b]"),
        case(
            "no pair for a Rust lifetime",
            "",
            "rs",
            (0, 0),
            "ifn f<'a>(<Esc>",
            "fn f<'a>()",
        ),
        case(
            "Markdown pairs backticks only",
            "",
            "md",
            (0, 0),
            "i(a) `b<Esc>",
            "(a) `b`",
        ),
        case(
            "typing the closer steps over",
            "",
            "json",
            (0, 0),
            "i[1]<Esc>",
            "[1]",
        ),
        // Auto-indent.
        case(
            "Enter indents after {",
            "fn f() {",
            "rs",
            (0, 0),
            "A<CR>x<Esc>",
            "fn f() {\n    x",
        ),
        case(
            "Enter in {} makes three lines",
            "fn f() {}",
            "rs",
            (0, 0),
            "$i<CR>x<Esc>",
            "fn f() {\n    x\n}",
        ),
        case(
            "o keeps the indent",
            "if x {\n    y\n}",
            "rs",
            (1, 0),
            "oz<Esc>",
            "if x {\n    y\n    z\n}",
        ),
        case(
            "O above",
            "def f():\n    y",
            "py",
            (1, 0),
            "Oz<Esc>",
            "def f():\n    z\n    y",
        ),
        // Surround.
        case("ysiw)", "word here", "txt", (0, 0), "ysiw)", "(word) here"),
        case(
            "yss\"",
            "word here",
            "txt",
            (0, 0),
            "yss\"",
            "\"word here\"",
        ),
        case("cs\"'", "say \"hi\"", "txt", (0, 5), "cs\"'", "say 'hi'"),
        case("ds(", "(a)", "txt", (0, 1), "ds(", "a"),
        case("visual S]", "abc", "txt", (0, 0), "vlS]", "[ab]c"),
        // Text objects.
        case("diw", "foo bar baz", "txt", (0, 5), "diw", "foo  baz"),
        case("daw", "foo bar baz", "txt", (0, 5), "daw", "foo baz"),
        case("di\"", "x = \"hi\" y", "txt", (0, 6), "di\"", "x = \"\" y"),
        case("da\"", "x = \"hi\" y", "txt", (0, 6), "da\"", "x = y"),
        case("di(", "f(a, b)", "txt", (0, 3), "di(", "f()"),
        case("da(", "f(a, b)", "txt", (0, 3), "da(", "f"),
        case("di{", "{ a }", "txt", (0, 2), "di{", "{}"),
        case("da{", "x {a} y", "txt", (0, 3), "da{", "x  y"),
        case("di[", "[1, 2]", "txt", (0, 1), "di[", "[]"),
        case("da[", "[1]x", "txt", (0, 1), "da[", "x"),
        case("dit", "<a>x</a>", "html", (0, 3), "dit", "<a></a>"),
        case("dat", "<b><a>x</a></b>", "html", (0, 6), "dat", "<b></b>"),
        case("dip", "a\nb\n\nc", "txt", (0, 0), "dip", "\nc"),
        case("dap", "a\nb\n\nc", "txt", (0, 0), "dap", "c"),
        // Block operations.
        case(">> then <<", "x", "txt", (0, 0), ">><<", "x"),
        case(
            "3>> indents three lines",
            "a\nb\nc\nd",
            "txt",
            (0, 0),
            "3>>",
            "  a\n  b\n  c\nd",
        ),
        case(
            ">j indents two lines",
            "a\nb\nc",
            "txt",
            (0, 0),
            ">j",
            "  a\n  b\nc",
        ),
        case("visual > and <", "a\nb", "txt", (0, 0), "Vj>gv<", "a\nb"),
        case(
            "== reindents the line",
            "fn f() {\nx\n}",
            "rs",
            (1, 0),
            "==",
            "fn f() {\n    x\n}",
        ),
        case(
            "gg=G reindents the file",
            "fn f() {\nif a {\nb\n}\n}",
            "rs",
            (0, 0),
            "gg=G",
            "fn f() {\n    if a {\n        b\n    }\n}",
        ),
        case(
            "visual = reindents",
            "f(\nx,\n)",
            "js",
            (0, 0),
            "Vjj=",
            "f(\n    x,\n)",
        ),
        case("J joins with a space", "a\n  b", "txt", (0, 0), "J", "a b"),
        case("gJ joins without", "a\nb", "txt", (0, 0), "gJ", "ab"),
        case(
            "gqq reflows to 80",
            LONG,
            "txt",
            (0, 0),
            "gqq",
            "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron\npi rho sigma tau",
        ),
        case(
            "gqip keeps a comment leader",
            "// one two\n// three",
            "rs",
            (0, 0),
            "gqip",
            "// one two three",
        ),
        // `.` and undo / redo.
        case(
            ". repeats",
            "a\nb\nc",
            "txt",
            (0, 0),
            "A;<Esc>j.j.",
            "a;\nb;\nc;",
        ),
        case(
            ". repeats a surround",
            "x y",
            "txt",
            (0, 0),
            "ysiw)W.",
            "(x) (y)",
        ),
        case(
            "u undoes a surround",
            "word",
            "txt",
            (0, 0),
            "ysiw)u",
            "word",
        ),
        case("U redoes it", "word", "txt", (0, 0), "ysiw)uU", "(word)"),
        case(
            "u undoes ==",
            "fn f() {\nx\n}",
            "rs",
            (1, 0),
            "==u",
            "fn f() {\nx\n}",
        ),
        case("u undoes gq", LONG, "txt", (0, 0), "gqqu", LONG),
    ]
}

/// Every host x every vim basic.
#[test]
fn every_editable_buffer_is_a_full_vim_buffer() {
    let e = env();
    let mut failures: Vec<String> = Vec::new();
    for (n, c) in cases().iter().enumerate() {
        for &host in HOSTS {
            let mut b = build(&e, host, n, c.text, c.ext);
            b.editor.cursor = Index2::new(c.at.0, c.at.1);
            feed(&mut b, c.keys);
            let got = b.text();
            if got != c.want {
                failures.push(format!(
                    "{host:?} / {}: keys {:?}\n  want {:?}\n  got  {:?}",
                    c.what, c.keys, c.want, got
                ));
                continue;
            }
            if let Some(want) = c.cursor {
                let cur = (b.editor.cursor.row, b.editor.cursor.col);
                if cur != want {
                    failures.push(format!(
                        "{host:?} / {}: cursor want {want:?} got {cur:?}",
                        c.what
                    ));
                }
            }
            if b.editor.mode == EditorMode::Insert {
                failures.push(format!("{host:?} / {}: left in insert mode", c.what));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&e.dir);
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// The opt-outs hosts genuinely need still work: a host can turn the
/// aids off (the `:` line and single-line prompts never get Enter
/// splitting anyway).
#[test]
fn a_host_can_still_opt_out() {
    let mut b = Buffer::scratch_host_persisted("[x]".into(), String::new());
    assert_eq!(b.opts(), crate::BufferOpts::vim_full());
    b.set_opts(crate::BufferOpts {
        auto_indent: false,
        auto_pairs: false,
        textwidth: 40,
    });
    feed(&mut b, "i(x<Esc>");
    assert_eq!(b.text(), "(x");
}
