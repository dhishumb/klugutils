//! Every non-ASCII character in the text earwig's window draws must be in
//! egui's default fonts: a missing glyph renders as an empty box.
//!
//! Reads the string and char literals of the UI sources (earwig-ui, the
//! app shell, and earwig-core, whose table cells, labels and details
//! texts the window shows) and looks each character up in the charmaps of
//! the fonts egui falls back through. `Fonts::has_glyph` is not used: it
//! reports false for every character of the font that also holds the
//! replacement glyph.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use egui::{FontDefinitions, FontFamily};
use skrifa::MetadataProvider;

/// Characters only used in monospace text (the details panes), which
/// egui draws with Hack first: they need not be in the proportional fonts.
const MONOSPACE_ONLY: &[char] = &['─', '→', '←'];

/// The files whose text with [`MONOSPACE_ONLY`] characters is drawn in
/// monospace (a details pane's body, the text dumps). Anywhere else one
/// is drawn proportional and shows as an empty box (the Profile pane's
/// Heap line, the "back to" link, until 0.11).
const MONOSPACE_FILES: &[&str] = &[
    "earwig-ui/src/views.rs",
    "earwig-ui/src/detail/build.rs",
    "earwig-core/src/aws.rs",
];

fn families() -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
    let defs = FontDefinitions::default();
    let chain = |family: FontFamily| -> Vec<Vec<u8>> {
        defs.families[&family]
            .iter()
            .map(|name| defs.font_data[name].font.to_vec())
            .collect()
    };
    (
        chain(FontFamily::Proportional),
        chain(FontFamily::Monospace),
    )
}

fn covered(fonts: &[Vec<u8>], c: char) -> bool {
    fonts.iter().any(|data| {
        skrifa::FontRef::from_index(data, 0).is_ok_and(|f| f.charmap().map(c).is_some())
    })
}

/// Non-ASCII characters inside string and char literals, with their line.
fn literal_chars(src: &str) -> Vec<(char, usize)> {
    let b: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut line = 1;
    let mut i = 0;
    let push = |out: &mut Vec<(char, usize)>, c: char, line: usize| {
        if !c.is_ascii() {
            out.push((c, line));
        }
    };
    // Decode `\u{...}` at b[i] == '\\'; returns the char and the index after.
    let unicode_escape = |i: usize| -> Option<(char, usize)> {
        if b.get(i + 1) != Some(&'u') || b.get(i + 2) != Some(&'{') {
            return None;
        }
        let end = (i + 3..b.len()).find(|&j| b[j] == '}')?;
        let hex: String = b[i + 3..end].iter().filter(|c| **c != '_').collect();
        Some((
            char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?,
            end + 1,
        ))
    };
    while i < b.len() {
        let c = b[i];
        if c == '\n' {
            line += 1;
            i += 1;
        } else if c == '/' && b.get(i + 1) == Some(&'/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && b.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < b.len() && !(b[i] == '*' && b[i + 1] == '/') {
                if b[i] == '\n' {
                    line += 1;
                }
                i += 1;
            }
            i += 2;
        } else if c == 'r'
            && (b.get(i + 1) == Some(&'"') || b.get(i + 1) == Some(&'#'))
            && (i == 0 || !(b[i - 1].is_alphanumeric() || b[i - 1] == '_'))
        {
            // Raw string r"..." or r#"..."#.
            let mut j = i + 1;
            let mut hashes = 0;
            while b.get(j) == Some(&'#') {
                hashes += 1;
                j += 1;
            }
            if b.get(j) != Some(&'"') {
                i += 1;
                continue;
            }
            j += 1;
            loop {
                if j >= b.len() {
                    break;
                }
                if b[j] == '"' && (0..hashes).all(|k| b.get(j + 1 + k) == Some(&'#')) {
                    j += 1 + hashes;
                    break;
                }
                if b[j] == '\n' {
                    line += 1;
                }
                push(&mut out, b[j], line);
                j += 1;
            }
            i = j;
        } else if c == '"' {
            let mut j = i + 1;
            while j < b.len() && b[j] != '"' {
                if b[j] == '\\' {
                    if let Some((u, next)) = unicode_escape(j) {
                        push(&mut out, u, line);
                        j = next;
                        continue;
                    }
                    if b.get(j + 1) == Some(&'\n') {
                        line += 1;
                    }
                    j += 2;
                    continue;
                }
                if b[j] == '\n' {
                    line += 1;
                }
                push(&mut out, b[j], line);
                j += 1;
            }
            i = j + 1;
        } else if c == '\'' {
            // A char literal ('x', '\n', '\u{2026}') or a lifetime ('a).
            if b.get(i + 1) == Some(&'\\') {
                if let Some((u, next)) = unicode_escape(i + 1) {
                    push(&mut out, u, line);
                    i = next + 1;
                } else {
                    i += 4;
                }
            } else if b.get(i + 2) == Some(&'\'') {
                push(&mut out, b[i + 1], line);
                i += 3;
            } else {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    out
}

/// The source without its test module (by convention at the end).
fn without_tests(src: &str) -> &str {
    let cut = ["#[cfg(test)]", "#[cfg(all(test"]
        .iter()
        .filter_map(|m| src.find(m))
        .min()
        .unwrap_or(src.len());
    &src[..cut]
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs")
            && p.file_name().is_some_and(|n| n != "tests.rs")
        {
            out.push(p);
        }
    }
}

#[test]
fn every_drawn_glyph_is_in_eguis_default_fonts() {
    let (prop, mono) = families();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    rust_files(&root.join("earwig-ui/src"), &mut files);
    rust_files(&root.join("earwig-core/src"), &mut files);
    files.push(root.join("earwig/src/app.rs"));
    // The app shell's modules (side panel, shell proxy, tour).
    rust_files(&root.join("earwig/src/app"), &mut files);
    let mut seen: BTreeMap<char, String> = BTreeMap::new();
    let mut missing = Vec::new();
    for f in &files {
        let src = std::fs::read_to_string(f).unwrap();
        for (c, line) in literal_chars(without_tests(&src)) {
            let at = format!("{}:{line}", f.strip_prefix(&root).unwrap_or(f).display());
            seen.entry(c).or_insert_with(|| at.clone());
            let rel = f
                .strip_prefix(&root)
                .unwrap_or(f)
                .to_string_lossy()
                .replace('\\', "/");
            let ok = if MONOSPACE_ONLY.contains(&c) && MONOSPACE_FILES.contains(&rel.as_str()) {
                covered(&mono, c)
            } else {
                covered(&prop, c)
            };
            if !ok {
                missing.push(format!("{c:?} U+{:04X} at {at}", c as u32));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "glyphs egui's default fonts do not have (they draw as an empty box):\n{}",
        missing.join("\n")
    );
    // The scan finds what it should (so an empty result is not a parser bug).
    for c in ['…', '·', '\u{1F512}'] {
        assert!(seen.contains_key(&c), "{c:?} not found in the sources");
    }
    println!(
        "{} distinct non-ASCII characters checked: {}",
        seen.len(),
        seen.keys().collect::<String>()
    );
}

#[test]
fn the_check_tells_missing_from_present() {
    let (prop, mono) = families();
    // Known from screenshots: these drew as boxes...
    for c in ['▲', '▼', '✘', '↑'] {
        assert!(!covered(&prop, c), "{c:?}");
    }
    // ... and these drew fine.
    for c in ['⏶', '⏷', '✔', '×', '…', '·', '≈'] {
        assert!(covered(&prop, c), "{c:?}");
    }
    for c in MONOSPACE_ONLY {
        assert!(covered(&mono, *c), "{c:?}");
    }
    assert_eq!(
        literal_chars("let a = \"x→y\"; // ▲\nlet b = '…'; let c = \"\\u{23F6}\"; fn f<'a>() {}"),
        vec![('→', 1), ('…', 2), ('\u{23F6}', 2)]
    );
}
