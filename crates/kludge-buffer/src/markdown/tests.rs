use super::*;
use std::time::Instant;

fn rows(src: &str, width: usize) -> Vec<String> {
    layout(src, width)
        .text
        .split('\n')
        .map(str::to_string)
        .collect()
}

fn style_of(r: &Rendered, row: usize, needle: &str) -> Style {
    let text = r.text.split('\n').nth(row).unwrap();
    let at = text
        .find(needle)
        .unwrap_or_else(|| panic!("{needle:?} in {text:?}"));
    r.segs[row]
        .iter()
        .find(|s| s.0 <= at && at < s.1)
        .map(|s| s.2)
        .unwrap()
}

#[test]
fn headings_atx_and_setext() {
    assert_eq!(
        rows(
            "# Title\n\n## Sub ##\n\n### Three\n\nSetext\n===\n\nTwo\n---\n",
            80
        ),
        vec![
            "Title", "=====", "", "Sub", "---", "", "Three", "", "Setext", "======", "", "Two",
            "---"
        ]
    );
    let r = layout("# Title\n\ntext\n", 80);
    assert_eq!(r.headings, vec![0]);
    assert!(
        style_of(&r, 0, "Title")
            .add_modifier
            .contains(Modifier::BOLD)
    );
}

#[test]
fn paragraphs_soft_wrap_and_hard_breaks() {
    let src = "one two three\nfour five six seven\n\nnext para  \nbroken here\\\nand here\n";
    assert_eq!(
        rows(src, 80),
        vec![
            "one two three four five six seven",
            "",
            "next para",
            "broken here",
            "and here"
        ]
    );
    assert_eq!(
        rows("one two three four five six seven", 12),
        vec!["one two", "three four", "five six", "seven"]
    );
}

#[test]
fn lists_nest_number_and_box() {
    let src = "- a\n- b\n  - b1\n    - b11\n  - b2\n- c\n\n1. one\n2. two\n10. ten\n\n- [ ] todo\n- [x] done\n";
    assert_eq!(
        rows(src, 80),
        vec![
            "- a",
            "- b",
            "  - b1",
            "    - b11",
            "  - b2",
            "- c",
            "",
            "1. one",
            "2. two",
            "10. ten",
            "",
            "- [ ] todo",
            "- [x] done",
        ]
    );
    // `*` and `+` bullets render as `-`; a wrapped item hangs under its text.
    assert_eq!(
        rows("* alpha beta gamma delta\n+ x\n", 14),
        vec!["- alpha beta", "  gamma delta", "- x"]
    );
    let r = layout("- [x] done\n", 80);
    assert_eq!(style_of(&r, 0, "[x]").fg, Some(Color::LightGreen));
}

#[test]
fn loose_list_keeps_its_blank_lines() {
    assert_eq!(
        rows("- a\n\n- b\n\n  more b\n", 80),
        vec!["- a", "", "- b", "", "  more b"]
    );
}

#[test]
fn block_quotes_and_nesting() {
    assert_eq!(
        rows("> quoted text\n> more\n>\n> > inner\n\nafter\n", 80),
        vec!["| quoted text more", "| ", "| | inner", "", "after"]
    );
    // Lazy continuation stays in the quote; the bar is dim.
    let r = layout("> a\nlazy\n", 80);
    assert_eq!(r.text, "| a lazy");
    assert_eq!(style_of(&r, 0, "|").fg, Some(Color::DarkGray));
}

#[test]
fn fenced_and_indented_code() {
    let src = "text\n\n```rust\nfn main() {}\n    let x = 1;\n```\n\n    indented code\n    more\n\n~~~\nplain ~~~ fence\n~~~\n";
    assert_eq!(
        rows(src, 80),
        vec![
            "text",
            "",
            "  fn main() {}",
            "      let x = 1;",
            "",
            "  indented code",
            "  more",
            "",
            "  plain ~~~ fence",
        ]
    );
    // Code is not wrapped (the viewer scrolls sideways).
    let long = format!("```\n{}\n```\n", "x".repeat(50));
    assert_eq!(rows(&long, 20), vec![format!("  {}", "x".repeat(50))]);
}

#[test]
fn fenced_rust_and_json_are_highlighted() {
    for (lang, code, word) in [
        ("rust", "fn main() { let x = 1; }", "fn"),
        ("json", "{\"key\": 1, \"b\": true}", "true"),
    ] {
        let r = layout(&format!("```{lang}\n{code}\n```\n"), 80);
        let st = style_of(&r, 0, word);
        assert!(st.fg.is_some() && st != Style::default(), "{lang}: {st:?}");
        // Some span besides the indent and plain-gray carries a colour.
        assert!(
            r.segs[0]
                .iter()
                .filter(|s| s.2.fg.is_some() && s.2.fg != Some(Color::Gray))
                .count()
                >= 1,
            "{lang}: {:?}",
            r.segs[0]
        );
    }
    // An unknown language is plain.
    let r = layout("```nosuchlang\nabc\n```\n", 80);
    assert_eq!(style_of(&r, 0, "abc").fg, Some(Color::Gray));
}

#[test]
fn inline_spans() {
    let r = layout(
        "a `code` **bold** *it* _em_ ~~gone~~ snake_case_name 2 * 3 * 4 \\*lit\\*\n",
        200,
    );
    assert_eq!(
        r.text,
        "a code bold it em gone snake_case_name 2 * 3 * 4 *lit*"
    );
    assert_eq!(style_of(&r, 0, "code").fg, Some(Color::LightYellow));
    assert!(
        style_of(&r, 0, "bold")
            .add_modifier
            .contains(Modifier::BOLD)
    );
    assert!(
        style_of(&r, 0, "it ")
            .add_modifier
            .contains(Modifier::ITALIC)
    );
    assert!(
        style_of(&r, 0, "em")
            .add_modifier
            .contains(Modifier::ITALIC)
    );
    assert!(
        style_of(&r, 0, "gone")
            .add_modifier
            .contains(Modifier::CROSSED_OUT)
    );
    assert_eq!(style_of(&r, 0, "snake"), Style::default());
    // Nested: bold inside italic.
    let r = layout("*a **b** c*\n", 80);
    assert_eq!(r.text, "a b c");
    let b = style_of(&r, 0, "b");
    assert!(b.add_modifier.contains(Modifier::BOLD) && b.add_modifier.contains(Modifier::ITALIC));
}

#[test]
fn links_images_and_wiki_links() {
    let r = layout(
        "see [the docs](https://x.dev/a \"t\") and <https://y.dev> or [https://z.dev](https://z.dev)\n",
        200,
    );
    assert_eq!(
        r.text,
        "see the docs (https://x.dev/a) and https://y.dev or https://z.dev"
    );
    assert!(
        style_of(&r, 0, "docs")
            .add_modifier
            .contains(Modifier::UNDERLINED)
    );
    assert_eq!(style_of(&r, 0, "(https://x").fg, Some(Color::DarkGray));
    assert_eq!(
        rows("![a cat](cat.png)\n\nlink [[My Note]] here\n", 80),
        vec!["[image: a cat]", "", "link [[My Note]] here"]
    );
    let r = layout("link [[My Note]] here\n", 80);
    assert_eq!(style_of(&r, 0, "[[My").fg, Some(Color::LightCyan));
}

#[test]
fn tables_align_columns_with_box_drawing() {
    let src =
        "| Name | Qty | Note |\n|:-----|----:|:----:|\n| apple | 3 | `x` |\n| kiwi | 120 | ok |\n";
    assert_eq!(
        rows(src, 80),
        vec![
            "Name  \u{2502} Qty \u{2502} Note",
            "\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{253c}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{253c}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}",
            "apple \u{2502}   3 \u{2502}  x",
            "kiwi  \u{2502} 120 \u{2502}  ok",
        ]
    );
    let r = layout(src, 80);
    assert!(
        style_of(&r, 0, "Name")
            .add_modifier
            .contains(Modifier::BOLD)
    );
}

#[test]
fn horizontal_rules() {
    assert_eq!(
        rows("a\n\n---\n\nb\n\n* * *\n", 10),
        vec!["a", "", "----------", "", "b", "", "----------"]
    );
}

#[test]
fn width_40_vs_120_rewraps() {
    let para = "lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor incididunt ut labore et dolore magna aliqua";
    let src = format!("# Head\n\n{para}\n\n- {para}\n");
    let narrow = layout(&src, 40);
    let wide = layout(&src, 120);
    assert!(
        narrow.rows() > wide.rows(),
        "{} vs {}",
        narrow.rows(),
        wide.rows()
    );
    for (r, w) in [(&narrow, 40), (&wide, 120)] {
        for line in r.text.split('\n') {
            assert!(line.chars().count() <= w, "{line:?} wider than {w}");
        }
    }
    // The words survive the wrap, in order.
    let words =
        |r: &Rendered| -> String { r.text.split_whitespace().collect::<Vec<_>>().join(" ") };
    assert_eq!(words(&narrow), words(&wide));
}

#[test]
fn source_mapping_is_monotonic_and_finds_headings() {
    let src = "# A\n\npara one\n\n## B\n\n- x\n- y\n\n```\ncode\n```\n";
    let r = layout(src, 80);
    assert!(r.src.windows(2).all(|w| w[0] <= w[1]));
    let b_row = r.row_of_source(4);
    assert_eq!(r.text.split('\n').nth(b_row), Some("B"));
    let code_row = r.row_of_source(10);
    assert_eq!(r.text.split('\n').nth(code_row), Some("  code"));
    assert_eq!(r.heading_at_or_before(code_row), Some(b_row));
}

/// Every construct, at two widths: nothing the renderer draws is outside
/// ASCII plus the box-drawing block (the glyph rule).
#[test]
fn output_is_ascii_or_box_drawing() {
    for w in [12, 40, 120] {
        let r = layout(FIXTURE, w);
        for (y, line) in r.text.split('\n').enumerate() {
            for c in line.chars() {
                assert!(
                    c.is_ascii() || ('\u{2500}'..='\u{259F}').contains(&c),
                    "row {y} {c:?} in {line:?}"
                );
            }
        }
    }
}

const FIXTURE: &str = "# Title\n\nSome *text* with **bold**, `code`, ~~x~~, [a link](http://a.b) and ![img](i.png).\n\n## Lists\n\n- one\n  - nested [[Wiki]]\n- [ ] task\n- [x] done\n\n1. first\n2. second\n\n> quote\n> > deeper\n\n```rust\nfn main() { println!(\"hi\"); }\n```\n\n| a | b |\n|---|--:|\n| 1 | 2 |\n\n---\n\nSetext\n======\n";

/// A 1 MB document lays out under 50 ms in release (`cargo test
/// --release -p kludge-buffer a_megabyte -- --nocapture` prints the
/// PROBE line: 32 ms). The debug bound is only a hang-catcher - a
/// wall-clock assertion under a loaded parallel test run is a flake.
#[test]
fn a_megabyte_document_renders_fast() {
    let mut src = String::new();
    let mut n = 0;
    while src.len() < 1024 * 1024 {
        n += 1;
        src.push_str(&format!(
            "## Section {n}\n\nParagraph {n} with *emphasis*, **strong**, `code` and a [link](https://example.com/{n}) that runs on long enough to wrap twice at eighty columns of width.\n\n- item one\n- item two with `x`\n  - nested\n\n| k | v |\n|---|---|\n| a | {n} |\n\n"
        ));
        if n % 20 == 0 {
            src.push_str("```rust\nfn f(x: u32) -> u32 { x + 1 }\n```\n\n");
        }
    }
    // Warm the syntax set (a one-off load, not per document).
    let _ = layout("```rust\nfn a() {}\n```\n", 80);
    let t = Instant::now();
    let r = layout(&src, 100);
    let took = t.elapsed();
    eprintln!(
        "PROBE markdown 1MB layout: {:.1} ms, {} rows",
        took.as_secs_f64() * 1e3,
        r.rows()
    );
    let limit = if cfg!(debug_assertions) { 5_000 } else { 50 };
    assert!(took.as_millis() < limit, "{took:?}");
}

#[test]
fn the_view_relays_out_only_on_a_new_revision_or_width_and_keeps_the_line() {
    let mut v = MarkdownView::new("# A\n\none\n\n## B\n\ntwo\n");
    v.ensure(80);
    v.ensure(80);
    assert_eq!(v.layouts(), 1, "same key: cached");
    v.pane_mut().view.cursor = v.rendered().row_of_source(4);
    v.ensure(40);
    assert_eq!(v.layouts(), 2, "a resize re-lays out");
    assert_eq!(
        v.rendered().source_of_row(v.pane().view.cursor),
        4,
        "cursor kept on B"
    );
    v.set_source("# A\n\none\n\n## B\n\ntwo\n".into(), 0);
    v.ensure(40);
    assert_eq!(v.layouts(), 2, "same revision: no layout");
    v.set_source("# A\n\none!\n\n## B\n\ntwo\n".into(), 1);
    v.ensure(40);
    assert_eq!(v.layouts(), 3);
    v.follow_source_line(6);
    let row = v.pane().view.cursor;
    assert_eq!(v.rendered().row_text(row), "two");
    assert_eq!(
        v.rendered().row_text(v.pane().view.top),
        "B",
        "top on the heading"
    );
}

#[test]
fn code_blocks_are_cached_across_edits() {
    let mut v = MarkdownView::new("```rust\nfn a() {}\n```\n\ntext\n");
    v.ensure(80);
    assert_eq!(v.code_highlights(), 1);
    v.set_source("```rust\nfn a() {}\n```\n\ntext edited\n".into(), 1);
    v.ensure(80);
    assert_eq!(v.code_highlights(), 1, "the fence did not change");
}

#[test]
fn v_j_y_yanks_rendered_rows() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let mut v = MarkdownView::new("# Title\n\n- **one**\n- two\n");
    v.ensure(80);
    let regs = Registers::in_memory();
    for c in "jjVjy".chars() {
        v.key(&KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE), &regs);
    }
    assert_eq!(regs.get(None), "\n- one");
}

#[test]
fn markdown_paths() {
    for p in ["a.md", "b.MARKDOWN", "README", "readme", "x.mkd"] {
        assert!(is_markdown_path(Path::new(p)), "{p}");
    }
    for p in ["a.rs", "README.txt", "notes"] {
        assert!(!is_markdown_path(Path::new(p)), "{p}");
    }
}

/// A terminal viewer becomes a `SuspendAndRun` (the resolved program, the
/// extra words then the path, the file's directory) - nothing spawned
/// here; neither it nor the opener on `PATH`: the error.
#[cfg(unix)]
#[test]
fn a_terminal_viewer_is_a_suspend_and_run_and_a_missing_one_errors() {
    use kludge_tab_api::TabAction;
    let dir = std::env::temp_dir().join(format!("kludge-md-launch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let out = dir.join("argv.txt");
    fake_bin(&bin, "fakeview", &out);
    let doc = dir.join("doc.md");
    std::fs::write(&doc, "# x\n").unwrap();
    let env = vec![("PATH".to_string(), bin.display().to_string())];
    let External::Terminal { action, name } =
        open_external("fakeview --flag", &doc, Path::new("/"), env)
    else {
        panic!("a terminal viewer runs on the terminal");
    };
    assert_eq!(name, "fakeview");
    let TabAction::SuspendAndRun { program, args, cwd } = action else {
        panic!("SuspendAndRun");
    };
    assert_eq!(program, bin.join("fakeview").display().to_string());
    assert_eq!(args, ["--flag".to_string(), doc.display().to_string()]);
    assert_eq!(cwd, dir);
    assert!(!out.exists(), "nothing ran in this process");

    // Neither the viewer nor the OS opener on the (empty) PATH.
    let empty = dir.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let no_path = vec![("PATH".to_string(), empty.display().to_string())];
    let External::Detached(l) = open_external(
        "kludge-no-such-viewer-xyz",
        &doc,
        Path::new("/"),
        no_path.clone(),
    ) else {
        panic!("a missing viewer reports");
    };
    assert_eq!(
        l.wait(std::time::Duration::from_secs(5)),
        Some(Err(format!(
            "markdown viewer not found on PATH: kludge-no-such-viewer-xyz (nor {})",
            os_opener()
        )))
    );
    // An empty viewer with no opener either.
    let External::Detached(l) = open_external("", &doc, Path::new("/"), no_path) else {
        panic!("a missing opener reports");
    };
    assert_eq!(
        l.wait(std::time::Duration::from_secs(5)),
        Some(Err(format!(
            "markdown viewer not found on PATH: {}",
            os_opener()
        )))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// `resolve_viewer` over the child env's PATH: a terminal program, the
/// opener form (`open -a Typora`), an empty viewer, the fallback, and
/// neither.
#[cfg(unix)]
#[test]
fn resolve_viewer_reads_the_child_env_path() {
    let dir = std::env::temp_dir().join(format!("kludge-md-resolve-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let out = dir.join("unused.txt");
    fake_bin(&bin, "mdx", &out);
    let env = vec![("PATH".to_string(), bin.display().to_string())];
    assert_eq!(
        resolve_viewer("mdx  --theme dark", &env),
        Resolved::Tty {
            program: bin.join("mdx").display().to_string(),
            args: vec!["--theme".into(), "dark".into()],
        }
    );
    // No opener on this PATH yet.
    assert_eq!(
        resolve_viewer("glow -p", &env),
        Resolved::Missing {
            message: format!(
                "markdown viewer not found on PATH: glow (nor {})",
                os_opener()
            )
        }
    );
    fake_bin(&bin, os_opener(), &out);
    let opener = bin.join(os_opener());
    assert_eq!(
        resolve_viewer(&format!("{} -a Typora", os_opener()), &env),
        Resolved::Opener {
            program: opener.clone(),
            args: vec!["-a".into(), "Typora".into()],
            instead_of: None,
        }
    );
    assert_eq!(
        resolve_viewer("  ", &env),
        Resolved::Opener {
            program: opener.clone(),
            args: vec![],
            instead_of: None,
        }
    );
    assert_eq!(
        resolve_viewer("glow -p", &env),
        Resolved::Opener {
            program: opener,
            args: vec![],
            instead_of: Some("glow".into()),
        }
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
fn fake_bin(bin: &Path, name: &str, out: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let p = bin.join(name);
    std::fs::write(&p, format!("#!/bin/sh\necho \"$@\" > {}\n", out.display())).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
fn read_when_written(out: &Path) -> String {
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if let Ok(t) = std::fs::read_to_string(out)
            && t.ends_with('\n')
        {
            return t;
        }
        assert!(Instant::now() < deadline, "{} never written", out.display());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// The default viewer `mdx` when it isn't installed: the OS opener (a
/// fake one first on the child env's PATH) runs detached, and the report
/// says so; the opener form passes its words.
#[cfg(unix)]
#[test]
fn launch_falls_back_to_the_os_opener_when_mdx_is_missing() {
    let dir = std::env::temp_dir().join(format!("kludge-md-fallback-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let doc = dir.join("doc.md");
    std::fs::write(&doc, "# x\n").unwrap();
    let env = vec![("PATH".to_string(), bin.display().to_string())];

    let opener_out = dir.join("opener.txt");
    fake_bin(&bin, os_opener(), &opener_out);
    let External::Detached(l) = open_external("mdx", &doc, &dir, env.clone()) else {
        panic!("the opener runs detached");
    };
    assert_eq!(
        l.wait(std::time::Duration::from_secs(5)),
        Some(Ok(format!("mdx not found: opened with {}", os_opener())))
    );
    assert_eq!(
        read_when_written(&opener_out).trim(),
        doc.display().to_string()
    );

    let _ = std::fs::remove_file(&opener_out);
    let External::Detached(l) =
        open_external(&format!("{} -a Typora", os_opener()), &doc, &dir, env)
    else {
        panic!("the opener form runs detached");
    };
    assert_eq!(
        l.wait(std::time::Duration::from_secs(5)),
        Some(Ok(format!("opened doc.md in {}", os_opener())))
    );
    assert_eq!(
        read_when_written(&opener_out).trim(),
        format!("-a Typora {}", doc.display())
    );
    let _ = std::fs::remove_dir_all(&dir);
}
