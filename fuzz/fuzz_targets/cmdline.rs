//! Command lines: the shlex fork (`split`), the command parser with `;;` and aliases,
//! argument parsing and `{url}` variables (`runner::run`) against the builtin registry,
//! and the completion menu that is rebuilt on every keystroke in command mode.
//!
//! Invariant: nothing panics, whatever the line and the mode.

#![no_main]

use std::sync::OnceLock;

use ermine_core::command::{CommandParser, CommandRegistry, ParserConfig};
use ermine_core::commands::builtin_commands;
use ermine_core::completion::{Completion, Focus, Sources, TabEntry};
use ermine_core::config::Config;
use ermine_core::modeman::KeyMode;
use ermine_core::{runner, split};
use libfuzzer_sys::fuzz_target;

struct Fixture {
    registry: CommandRegistry,
    parser: ParserConfig,
    config: Config,
}

fn fixture() -> &'static Fixture {
    static F: OnceLock<Fixture> = OnceLock::new();
    F.get_or_init(|| {
        let config = Config::new();
        let mut parser = ParserConfig::default();
        parser.aliases = config.get_aliases().into_iter().collect();
        parser
            .aliases
            .insert("x".into(), "open -t {url} ;; tab-close".into());
        Fixture {
            registry: builtin_commands(),
            parser,
            config,
        }
    })
}

fn resolve(name: &str) -> Result<String, String> {
    match name {
        "url" => Ok("https://example.com/a?b=c".into()),
        "url:host" => Ok("example.com".into()),
        "title" => Ok("A {url} title".into()),
        "clipboard" => Ok("x ;; y {url}".into()),
        _ => Err(format!("no {name}")),
    }
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let f = fixture();
    split::split(text, false);
    split::split(text, true);
    for maxsplit in [None, Some(0), Some(1), Some(2)] {
        split::simple_split(text, false, maxsplit);
        split::simple_split(text, true, maxsplit);
    }
    let mode = KeyMode::ALL[data.first().map_or(0, |b| *b as usize) % KeyMode::ALL.len()];
    let _ = runner::run(text, Some(2), &f.registry, &f.parser, mode, resolve);
    let _ = runner::run(text, None, &f.registry, &f.parser, KeyMode::Normal, resolve);
    // The completion-time parses; `runner::run` above already covers `find_similar`, the
    // costly part (an edit distance to every command).
    for (partial, keep) in [(true, true), (true, false), (false, true)] {
        let _ =
            CommandParser::new(partial, false).parse_all(text, &f.registry, &f.parser, true, keep);
    }
    let tabs = [TabEntry {
        title: "Example".into(),
        url: "https://example.com/".into(),
        panes: vec![("Example".into(), "https://example.com/".into())],
        focused: 0,
    }];
    let history = [("https://example.org/x".into(), "Hist".into())];
    let quickmarks = [("gh".into(), "https://github.com".into())];
    let bindings = [("normal".into(), "gg".into(), "scroll-to-perc 0".into())];
    let sources = Sources {
        registry: &f.registry,
        config: &f.config,
        tabs: &tabs,
        history: &history,
        sessions: &["default".into()],
        quickmarks: &quickmarks,
        bookmarks: &[],
        folders: &["Work".into()],
        bindings: &bindings,
    };
    let mut c = Completion::for_text(text, &sources);
    for focus in [
        Focus::Next,
        Focus::NextCategory,
        Focus::Prev,
        Focus::PrevPage,
        Focus::NextPage,
    ] {
        c.focus(focus);
        let _ = c.text();
    }
});
