//! Hostile input for the parsers that read files a user may get from elsewhere
//! (config.toml, bookmarks.toml, quickmarks, the bookmark importers, URL patterns,
//! Markdown, command lines, key strings): mutated seeds must parse or fail, never panic.
//! A cheap stand-in until the cargo-fuzz targets exist; the generator is deterministic,
//! so a failure reproduces.

use ermine_core::config::{Config, Scope};
use ermine_core::urlmarks::{self, Bookmarks, Quickmarks};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// Pieces that tend to break hand-written parsers: delimiters, multi-byte characters,
/// unbalanced quotes and brackets, entities.
const PIECES: &[&str] = &[
    "<",
    ">",
    "\"",
    "'",
    "&",
    "&#",
    "&#x",
    ";",
    "=",
    "[",
    "]",
    "[[",
    "]]",
    "{",
    "}",
    "(",
    ")",
    "\\",
    "/",
    "//",
    "://",
    "*",
    ".",
    ":",
    "#",
    "\n",
    "\r",
    "\t",
    " ",
    "\0",
    "é",
    "\u{1F600}",
    "<DT>",
    "<H3",
    "<A HREF=",
    "</DL>",
    "<DL>",
    "ADD_DATE=",
    "`",
    "|",
    "-",
    "- ",
    "1. ",
    "**",
    "```",
    "> ",
    "# ",
    "](",
    "%",
    "%2",
    "@",
    "[[bookmark]]",
    "[[folder]]",
    "url = ",
    "\"\"\"",
    "<Ctrl-",
    "<",
    ";;",
    "-1",
    "999999999999999999999",
];

fn mutate(rng: &mut Rng, seed: &str) -> String {
    let mut s: Vec<char> = seed.chars().collect();
    for _ in 0..1 + rng.below(6) {
        match rng.below(4) {
            0 if !s.is_empty() => {
                let at = rng.below(s.len());
                s.truncate(at);
            }
            1 if !s.is_empty() => {
                let a = rng.below(s.len());
                let b = (a + rng.below(16)).min(s.len());
                s.drain(a..b);
            }
            _ => {
                let at = rng.below(s.len() + 1);
                let piece = PIECES[rng.below(PIECES.len())];
                for (i, c) in piece.chars().enumerate() {
                    s.insert(at + i, c);
                }
            }
        }
    }
    s.into_iter().collect()
}

fn run(name: &str, seeds: &[&str], f: impl Fn(&str)) {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15 ^ name.len() as u64);
    for i in 0..3000 {
        let seed = seeds[i % seeds.len()];
        let input = mutate(&mut rng, seed);
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&input)));
        assert!(r.is_ok(), "{name} panicked on {input:?}");
    }
}

const NETSCAPE: &str = "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<DL><p>\n<DT><H3 ADD_DATE=\"1\">Work</H3>\n\
<DL><p>\n<DT><A HREF=\"https://a.example/?x=1&amp;y=2\" ADD_DATE=\"1700000000\">A &amp; B</A>\n</DL><p>\n\
<DT><A HREF='https://b.example'>B &#x41; &#65;</A>\n</DL><p>\n";

const CHROME: &str = r#"{"roots":{"bookmark_bar":{"children":[{"type":"url","name":"A","url":"https://a.example","date_added":"13300000000000000"},{"type":"folder","name":"F","children":[{"type":"url","name":"B","url":"https://b.example"}]}],"type":"folder","name":"Bar"},"other":{"children":[],"type":"folder"}}}"#;

const BOOKMARKS_TOML: &str = "[[folder]]\npath = \"Work/Jira\"\n\n[[bookmark]]\nurl = \"https://a.example\"\n\
title = \"A\"\nfolder = \"Work\"\nadded = \"2024-01-01T00:00:00Z\"\n";

const CONFIG_TOML: &str = "[content]\njavascript.enabled = false\n[zoom]\ndefault = \"125%\"\n\
[bindings.commands.normal]\n\"<Ctrl-x>\" = \"tab-close\"\n[[pattern]]\nurl = \"*://*.example.com/*\"\n\
\"content.images\" = false\n";

#[test]
fn importers_survive_hostile_input() {
    run("netscape", &[NETSCAPE], |s| {
        urlmarks::parse_netscape(s);
    });
    run("chrome", &[CHROME], |s| {
        let _ = urlmarks::parse_chrome(s);
    });
    run(
        "qutebrowser",
        &["https://a.example A title\nhttps://b.example\n"],
        |s| {
            urlmarks::parse_qutebrowser(s);
        },
    );
}

#[test]
fn files_survive_hostile_input() {
    run("bookmarks.toml", &[BOOKMARKS_TOML], |s| {
        if let Ok((b, _)) = Bookmarks::from_toml(s) {
            let _ = Bookmarks::from_toml(&b.to_toml());
        }
    });
    run(
        "quickmarks",
        &["gh https://github.com\nddg https://duckduckgo.com/?q=a b\n"],
        |s| {
            let (q, _) = Quickmarks::parse(s);
            Quickmarks::parse(&q.to_text());
        },
    );
    run("config.toml", &[CONFIG_TOML], |s| {
        let _ = Config::new().load_toml(s, Scope::File);
    });
}

#[test]
fn patterns_and_markup_survive_hostile_input() {
    run(
        "urlmatch",
        &[
            "*://*.example.com:8080/path*",
            "<all_urls>",
            "https://[::1]/x",
            "file:///tmp/*",
        ],
        |s| {
            if let Ok(p) = ermine_core::urlmatch::UrlPattern::parse(s) {
                p.matches_str("https://sub.example.com:8080/path/x?q#f");
                p.matches_str(s);
            }
        },
    );
    run(
        "markdown",
        &[
            "# Title\n\n- a\n  - b\n\n| a | b |\n|---|---|\n| `x\\|y` | [l](u) |\n\n```\ncode\n```\n> q **b** *e* [x](javascript:1)",
        ],
        |s| {
            ermine_core::markdown::to_html(s);
        },
    );
    run("split", &["spawn -u 'a b' \"c \\\" d\" e\\ f"], |s| {
        ermine_core::split::split(s, false);
        ermine_core::split::split(s, true);
    });
    run("keys", &["<Ctrl-x><Alt-Shift-?>ab<Escape>"], |s| {
        let _ = ermine_core::keys::KeySequence::parse(s);
    });
}
