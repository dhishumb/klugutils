use super::*;
use crate::{
    Config, RawBell, RawClipboard, RawConfig, RawCursor, RawFont, RawLayout, RawMouse, RawNotify,
    RawRemote, RawShell, RawTheme, RawWindow, parse,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Counts warnings and errors logged while it is the subscriber: the
/// loader warns about a value it can't use and carries on.
struct Warnings(Arc<AtomicUsize>);

impl tracing::Subscriber for Warnings {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, e: &tracing::Event<'_>) {
        if *e.metadata().level() <= tracing::Level::WARN {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// `parse(text)`, and how many warnings it logged.
fn parse_counting(text: &str) -> (Config, usize) {
    let n = Arc::new(AtomicUsize::new(0));
    let cfg = tracing::subscriber::with_default(Warnings(n.clone()), || parse(text))
        .unwrap_or_else(|e| panic!("{e}\n{text}"));
    (cfg, n.load(Ordering::SeqCst))
}

/// The defaults as the template states them. `shell.login` is one line
/// for two platforms: true, macOS's default.
fn template_defaults() -> Config {
    let mut want = Config::default();
    want.shell.login = true;
    want
}

#[test]
fn every_default_line_uncommented_is_the_defaults() {
    let live = uncomment_defaults(CONFIG_TEMPLATE);
    let made_live = live
        .lines()
        .zip(CONFIG_TEMPLATE.lines())
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        made_live > 60,
        "only {made_live} lines uncommented:\n{live}"
    );
    let (cfg, warnings) = parse_counting(&live);
    assert_eq!(warnings, 0, "the template's defaults warn:\n{live}");
    assert_eq!(
        cfg,
        template_defaults(),
        "a default in config.toml is not the code's"
    );
    // As written, nothing live but the headers: no change either.
    let (cfg, warnings) = parse_counting(CONFIG_TEMPLATE);
    assert_eq!((cfg, warnings), (Config::default(), 0));
    // The counter counts.
    assert_eq!(parse_counting("[cursor]\nshape = \"blocky\"\n").1, 1);
}

/// `[scrollback] lines` is no longer a setting (Ply keeps
/// `ply_term::SCROLLBACK_ROWS` per pane), and a config that still has it
/// loads as if it didn't: no error, no warning, every other line applied.
/// A value the old parser refused (negative, a word) failed the whole
/// file before; it is passed over like any other now.
#[test]
fn a_config_with_scrollback_lines_still_loads_quietly() {
    for lines in ["500", "200000", "-1", "\"lots\""] {
        let text = format!(
            "[font]\nsize = 15\n\n[scrollback]\nlines = {lines}\n\n[bell]\naudible = true\n"
        );
        let (cfg, warnings) = parse_counting(&text);
        assert_eq!(warnings, 0, "lines = {lines} warned");
        assert_eq!(cfg.font.size, 15.0, "lines = {lines}: [font] lost");
        assert!(cfg.bell.audible, "lines = {lines}: [bell] lost");
        let mut want = Config::default();
        want.font.size = 15.0;
        want.font.line_height = cfg.font.line_height;
        want.bell.audible = true;
        assert_eq!(cfg, want, "lines = {lines}");
    }
    // Through `load`, from a file, as the window and plyd read it.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "[scrollback]\nlines = 50000\n[window]\ncols = 120\n").unwrap();
    assert_eq!(crate::load(&path).window.cols, 120);
}

#[test]
fn the_template_has_no_scrollback_section() {
    assert!(
        !CONFIG_TEMPLATE.contains("[scrollback]"),
        "[scrollback] is not a setting any more"
    );
    assert!(!CONFIG_EXAMPLE.contains("[scrollback]"));
    assert!(!starter().contains("[scrollback]"));
}

/// The words `[keys]` reads as options rather than chords: the string
/// patterns of `parse_keys`'s match arms, read from the source so an arm
/// added there is an option the template must name.
fn keys_table_words() -> Vec<String> {
    let src = include_str!("../lib.rs");
    let body = &src[src.find("fn parse_keys(").expect("parse_keys in lib.rs")..];
    let body = &body[body.find("match k.as_str() {").expect("its match")..];
    let body = &body[..body.find("chord =>").expect("its catch-all arm")];
    let mut words = Vec::new();
    for line in body.lines() {
        let Some((pat, _)) = line.split_once("=>") else {
            continue;
        };
        let pat = pat.trim();
        if !pat.starts_with('"') {
            continue;
        }
        for alt in pat.split('|') {
            words.push(alt.trim().trim_matches('"').to_string());
        }
    }
    words
}

#[test]
fn every_key_the_parser_takes_is_in_the_template() {
    // `[keys]` is read by hand (parse_keys): its option words, checked
    // against the parser's match arms. Anything else there is a chord,
    // which the template shows as indented examples.
    let keys_words = ["preset", "which_key_delay_ms", "option_space", "modes"];
    let mut arms = keys_table_words();
    arms.sort();
    let mut want: Vec<String> = keys_words.iter().map(|w| w.to_string()).collect();
    want.sort();
    assert_eq!(
        arms, want,
        "parse_keys's match arms and this list disagree: add the new word here and to config.toml"
    );

    // Every section of RawConfig, with the keys its parser accepts.
    // `[ai]` is ply-ai's (its own test there); `theme.ansi0..15` are
    // fields of RawTheme like the rest.
    let sections: Vec<(&str, &[&str])> = vec![
        ("font", serde_fields::<RawFont>()),
        ("theme", serde_fields::<RawTheme>()),
        ("cursor", serde_fields::<RawCursor>()),
        ("window", serde_fields::<RawWindow>()),
        ("mouse", serde_fields::<RawMouse>()),
        ("shell", serde_fields::<RawShell>()),
        ("bell", serde_fields::<RawBell>()),
        ("notify", serde_fields::<RawNotify>()),
        ("keys", &keys_words),
        ("clipboard", serde_fields::<RawClipboard>()),
        ("layout", serde_fields::<RawLayout>()),
        ("remote", serde_fields::<RawRemote>()),
    ];
    for (section, fields) in &sections {
        assert!(!fields.is_empty(), "[{section}]: no fields found");
    }
    for top in serde_fields::<RawConfig>() {
        assert!(
            sections.iter().any(|(s, _)| s == top),
            "RawConfig has a section `{top}` this test does not know: add it, with its struct, to `sections`"
        );
    }

    let m = Mentions::of(CONFIG_TEMPLATE);
    let mut missing = Vec::new();
    for (section, fields) in &sections {
        assert!(
            m.headers.iter().any(|h| h == section),
            "config.toml has no [{section}]"
        );
        for key in *fields {
            if !m.names(section, key) {
                missing.push(format!("{section}.{key}"));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "accepted by the parser but not a line in config.toml: {missing:?}"
    );
    assert!(m.names("theme", "ansi15"), "the ANSI colors are listed");

    // The other way: a key the template names that the parser would
    // ignore is a typo the user would copy.
    let mut unknown = Vec::new();
    for (section, key) in &m.keys {
        let top = section.split('.').next().unwrap_or_default();
        if top == "ai" || section.starts_with("keys.modes.") {
            continue;
        }
        match sections.iter().find(|(s, _)| s == section) {
            Some((_, fields)) if fields.contains(&key.as_str()) => {}
            _ => unknown.push(format!("{section}.{key}")),
        }
    }
    assert!(
        unknown.is_empty(),
        "config.toml names keys the parser ignores: {unknown:?}"
    );
    for h in &m.headers {
        let top = h.split('.').next().unwrap_or_default();
        assert!(
            top == "ai" || sections.iter().any(|(s, _)| *s == top),
            "config.toml has a table [{h}] nothing reads"
        );
    }
    // The option words are not read as chords.
    for w in keys_words.iter().filter(|w| **w != "modes") {
        let cfg = parse(&format!("[keys]\n{w} = \"x\"\n")).unwrap();
        assert!(cfg.keys.direct.is_empty(), "`{w}` is read as a chord");
    }
}

#[test]
fn the_starter_is_the_template_with_the_old_starter_s_choice_live() {
    let starter = starter();
    // Line for line the template, but for the starter's choices.
    let changed: Vec<(&str, &str)> = starter
        .lines()
        .zip(CONFIG_TEMPLATE.lines())
        .filter(|(a, b)| a != b)
        .collect();
    assert_eq!(starter.lines().count(), CONFIG_TEMPLATE.lines().count());
    assert_eq!(changed.len(), STARTER_CHOICES.len(), "{changed:#?}");
    let (line, was) = changed[0];
    assert!(
        line.starts_with("preset = \"dracula\"")
            && line.contains("# starter choice; the built-in default is \"ply\". the whole look"),
        "{line}"
    );
    assert_eq!(
        line.find('#'),
        was.find(" #").map(|i| i + 1),
        "comment column kept"
    );

    // What a fresh install got before the template: the installer's
    // heredoc up to 3.27.0, as it wrote it. The same Config.
    let old = include_str!("../../testdata/starter-3.27.toml");
    let (was, warnings_was) = parse_counting(old);
    let (now, warnings_now) = parse_counting(&starter);
    assert_eq!((warnings_was, warnings_now), (0, 0));
    assert_eq!(now, was, "a fresh install gets another config than before");
    assert_ne!(now.theme, Config::default().theme, "dracula, as before");
}

#[test]
fn the_palette_s_choices_save_into_the_starter_and_keep_it() {
    // A fresh install's file, then the theme and font pickers, `font
    // size` and `notify off`: each sets its own line, every comment stays,
    // and the file still parses to what was chosen.
    let dir = scratch("palette");
    let path = dir.join("config.toml");
    std::fs::write(&path, starter()).unwrap();
    crate::save_theme_preset(&path, "Nord").unwrap();
    crate::save_font_family(&path, "JetBrains Mono").unwrap();
    crate::save_font_size(&path, 16.0).unwrap();
    crate::save_notify_enabled(&path, false).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    for line in CONFIG_TEMPLATE.lines().filter(|l| l.starts_with('#')) {
        assert!(
            text.contains(line) || line.starts_with("# preset = "),
            "lost: {line}\n{text}"
        );
    }
    let (cfg, warnings) = parse_counting(&text);
    assert_eq!(warnings, 0);
    assert_eq!(cfg.theme, crate::preset_theme("Nord").unwrap());
    assert_eq!(cfg.font.family.as_deref(), Some("JetBrains Mono"));
    assert_eq!((cfg.font.size, cfg.font.line_height), (16.0, 20.5));
    assert!(!cfg.notify.enabled);
    // The choice landed in its own table, not after a later one.
    let font = text.find("\n[font]\n").unwrap();
    let family = text.find("\nfamily = \"JetBrains Mono\"").unwrap();
    assert!(
        font < family && family < text.find("\n[theme]\n").unwrap(),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_example_is_the_template_under_its_header() {
    let (head, rest) = CONFIG_EXAMPLE.split_at(CONFIG_EXAMPLE.find("\n\n").unwrap() + 2);
    assert_eq!(head.trim_end().lines().count(), 2, "{head}");
    assert!(head.contains("rewritten by Ply") && head.contains("config.toml"));
    assert_eq!(rest, CONFIG_TEMPLATE);
    // The template names where the config lives, and that Ply leaves it.
    assert!(
        CONFIG_TEMPLATE.starts_with("# Plyterm configuration: ~/.klugutils/data/ply/config.toml\n")
    );
    assert!(CONFIG_TEMPLATE.contains("Ply never rewrites this file on its own"));
}

#[test]
fn the_readme_s_config_block_is_a_sample_of_the_template() {
    // README's Configuration shows a few options and points at the
    // template for the rest; each one it shows must be one the template
    // names, so the sample can't keep an option that is gone.
    let readme = include_str!("../../../../README.md");
    let section = &readme[readme
        .find("\n## Configuration\n")
        .expect("README: ## Configuration")..];
    assert!(section.contains("config.example.toml") && section.contains("ply config-template"));
    let block = &section[section.find("```toml\n").expect("its toml block") + 8..];
    let block = &block[..block.find("```").unwrap()];
    let shown = Mentions::of(block);
    assert!(shown.keys.len() >= 5, "{block}");
    let template = Mentions::of(CONFIG_TEMPLATE);
    for (s, k) in &shown.keys {
        assert!(
            template.names(s, k),
            "README shows {s}.{k}, which config.toml does not name"
        );
    }
    parse(block).expect("README's sample parses");
}

#[test]
fn no_secret_is_in_the_template() {
    // `api_key` is shown, as a placeholder; a real key belongs in the
    // variable `api_key_env` names.
    let lines: Vec<&str> = CONFIG_TEMPLATE
        .lines()
        .filter(|l| l.trim_start_matches(['#', ' ']).starts_with("api_key ="))
        .collect();
    assert!(!lines.is_empty(), "api_key is not shown");
    for l in lines {
        let value = l.split_once('=').unwrap().1.trim();
        assert!(value.starts_with("\"<") && value.contains(">\""), "{l}");
        assert!(l.contains("secret"), "{l}");
    }
    for word in ["sk-", "ghp_", "token = \""] {
        assert!(!CONFIG_TEMPLATE.contains(word), "{word}");
    }
}

#[test]
fn the_installer_writes_the_starter_from_the_template() {
    let script = include_str!("../../../../scripts/install.sh");
    assert!(
        script.contains("\"$cli\" config-template >"),
        "install.sh writes a fresh config from `ply config-template`"
    );
    assert!(
        script.contains("\"$cli\" config-template --example >"),
        "install.sh writes config.example.toml from `ply config-template --example`"
    );
    assert!(
        !script.lines().any(|l| l.trim() == "[font]"),
        "install.sh still has a config of its own"
    );
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ply-template-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn the_example_file_is_the_template_and_only_it_is_written() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("example");
    let config = dir.join("config.toml");
    let example = dir.join(EXAMPLE_FILE);
    let mine = "[font]\nsize = 15   # mine\n";
    std::fs::write(&config, mine).unwrap();
    let config_bytes = || std::fs::read(&config).unwrap();

    // Missing: written, 0600.
    assert!(write_example(&config).unwrap());
    assert_eq!(std::fs::read_to_string(&example).unwrap(), CONFIG_EXAMPLE);
    assert_eq!(
        std::fs::metadata(&example).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(parse(CONFIG_EXAMPLE).unwrap(), Config::default());

    // Equal: untouched (not even rewritten with the same bytes).
    let before = std::fs::metadata(&example).unwrap().modified().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    assert!(!write_example(&config).unwrap());
    assert_eq!(
        std::fs::metadata(&example).unwrap().modified().unwrap(),
        before
    );

    // Stale (an older version's, or edited): rewritten.
    std::fs::write(&example, "# an older template\n[font]\nsize = 14\n").unwrap();
    assert!(write_example(&config).unwrap());
    assert_eq!(std::fs::read_to_string(&example).unwrap(), CONFIG_EXAMPLE);

    // A link at the example's path is replaced, not written through.
    let elsewhere = dir.join("elsewhere.toml");
    std::fs::write(&elsewhere, "keep").unwrap();
    std::fs::remove_file(&example).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &example).unwrap();
    assert!(write_example(&config).unwrap());
    assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "keep");
    assert!(!std::fs::symlink_metadata(&example).unwrap().is_symlink());
    // Nor is a link planted at the temporary file's name.
    let planted = dir.join(format!(".{EXAMPLE_FILE}.{}", std::process::id()));
    std::os::unix::fs::symlink(&elsewhere, &planted).unwrap();
    std::fs::write(&example, "stale").unwrap();
    assert!(write_example(&config).unwrap());
    assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "keep");
    assert!(std::fs::symlink_metadata(&planted).is_err());
    assert_eq!(std::fs::read_to_string(&example).unwrap(), CONFIG_EXAMPLE);
    assert_eq!(config_bytes(), mine.as_bytes());

    // A config that is the example's path, or a link to it: refused, and
    // the file is untouched.
    let odd = dir.join("odd");
    std::fs::create_dir_all(&odd).unwrap();
    let odd_config = odd.join(EXAMPLE_FILE);
    std::fs::write(&odd_config, mine).unwrap();
    assert!(write_example(&odd_config).is_err());
    assert_eq!(std::fs::read(&odd_config).unwrap(), mine.as_bytes());
    std::os::unix::fs::symlink(&odd_config, odd.join("config.toml")).unwrap();
    assert!(
        write_example(&odd.join("config.toml")).is_err(),
        "config.toml a link to config.example.toml"
    );
    assert_eq!(std::fs::read(&odd_config).unwrap(), mine.as_bytes());

    // An unwritable folder: an error from write_example, a log line from
    // refresh_example, nothing else; no stray temporary file.
    let ro = dir.join("ro");
    std::fs::create_dir_all(&ro).unwrap();
    std::fs::write(ro.join("config.toml"), mine).unwrap();
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o500)).unwrap();
    assert!(write_example(&ro.join("config.toml")).is_err());
    refresh_example(&ro.join("config.toml"));
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o700)).unwrap();
    let names: Vec<_> = std::fs::read_dir(&ro)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["config.toml"]);
    assert_eq!(
        std::fs::read(ro.join("config.toml")).unwrap(),
        mine.as_bytes()
    );

    // No folder yet (nothing has run): made, owner-only, with the example
    // in it and no config.
    let fresh = dir.join("fresh").join("ply");
    assert!(write_example(&fresh.join("config.toml")).unwrap());
    assert_eq!(
        std::fs::metadata(&fresh).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert!(!fresh.join("config.toml").exists());

    // A config named with no folder (a bare PLY_CONFIG): beside it.
    assert_eq!(
        example_path(Path::new("p.toml")),
        Path::new(".").join(EXAMPLE_FILE)
    );
    assert_eq!(config_bytes(), mine.as_bytes());
    let _ = std::fs::remove_dir_all(dir);
}
