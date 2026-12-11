//! `ply keys [--json|--tsv] [query]`: every key of the keymap in use, as
//! the `cmd+?` help lists them, printed for a person or a program (Pluck's
//! search over every product's keys reads `--json`).
//!
//! The rows are `crate::help::build`'s, from the same keymap the window
//! would load: the preset plus the config's `[keys]` changes, then the
//! built-in modes (copy mode, the search, the confirms). The shapes are
//! `klug_help`'s export, the one every product prints. Nothing here opens
//! a window or talks to plyd: it reads the config file and prints.

use std::io::Write;
use std::path::Path;

use klug_help::Help;

use crate::keymap::Keymap;

const USAGE: &str = "usage: ply keys [--json|--tsv] [query]";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// `keys  what  (topic)`, one row a line.
    Text,
    Json,
    Tsv,
}

/// What was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    pub format: Format,
    /// The words after the options, joined: every one must be in a row
    /// (`Help::filter`). Empty keeps every row.
    pub query: String,
}

/// The arguments after `keys`. `Ok(None)`: `--help`. A word after `--`
/// is query even if it starts with `-`.
pub fn parse(args: &[String]) -> Result<Option<Ask>, String> {
    let mut format: Option<Format> = None;
    let mut words: Vec<&str> = Vec::new();
    let mut options = true;
    for a in args {
        let a = a.as_str();
        let pick = match a {
            _ if !options => None,
            "--" => {
                options = false;
                continue;
            }
            "-h" | "--help" => return Ok(None),
            "--json" => Some(Format::Json),
            "--tsv" => Some(Format::Tsv),
            s if s.starts_with('-') && s.len() > 1 => {
                return Err(format!("unknown option {s} (--json or --tsv)"));
            }
            _ => None,
        };
        match (pick, format) {
            (Some(p), Some(f)) if p != f => return Err("--json or --tsv, not both".into()),
            (Some(p), _) => format = Some(p),
            (None, _) => words.push(a),
        }
    }
    Ok(Some(Ask {
        format: format.unwrap_or(Format::Text),
        query: words.join(" "),
    }))
}

/// Wider keys than this overflow their column instead of pushing every
/// row's text to the right.
const KEY_COL_MAX: usize = 28;

/// The rows of `help` that match, in `format`. A machine format is a whole
/// document even with no rows; the text is empty then.
pub fn render(help: &Help, ask: &Ask) -> String {
    let help = help.filter(&ask.query);
    match ask.format {
        Format::Json => {
            let mut s = help.to_json("ply");
            s.push('\n');
            s
        }
        Format::Tsv => help.to_tsv(),
        Format::Text => {
            let rows = help.rows();
            let col = rows
                .iter()
                .map(|r| r.keys.chars().count())
                .max()
                .unwrap_or(0)
                .min(KEY_COL_MAX);
            let mut out = String::new();
            for r in rows {
                let topic = klug_help::topic_of(r);
                out.push_str(&format!("{:<col$}  {}  ({topic})\n", r.keys, r.what));
            }
            out
        }
    }
}

/// `ply keys …` with the config at `config`: the exit code (0 printed rows,
/// 1 none matched, 2 bad arguments). Write errors on `out` (a reader that
/// stopped early, `ply keys | head`) are not this command's failure.
pub fn run_with(args: &[String], config: &Path, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let ask = match parse(args) {
        Ok(Some(ask)) => ask,
        Ok(None) => {
            let _ = writeln!(out, "{USAGE}");
            let _ = writeln!(
                out,
                "every key of the keymap in use ([keys] applied), as cmd+? lists them; \
                 a query keeps the rows holding every word"
            );
            return 0;
        }
        Err(e) => {
            let _ = writeln!(err, "ply keys: {e}\n{USAGE}");
            return 2;
        }
    };
    let km = Keymap::from_config(&ply_config::load(config).keys);
    let help = crate::help::build(&km);
    let matched = !help.filter(&ask.query).is_empty();
    let _ = out.write_all(render(&help, &ask).as_bytes());
    let _ = out.flush();
    if matched {
        0
    } else {
        let _ = writeln!(err, "ply keys: no key matches `{}`", ask.query);
        1
    }
}

/// `ply keys …` as typed: the config ply would load, stdout, stderr.
pub fn run(args: &[String]) -> i32 {
    run_with(
        args,
        &ply_config::default_path(),
        &mut std::io::stdout().lock(),
        &mut std::io::stderr().lock(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    /// Run with a scratch config holding `toml`: (code, stdout, stderr).
    fn keys(toml: &str, a: &[&str]) -> (i32, String, String) {
        // Tests run at once: a file of its own each.
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("ply-keys-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, toml).unwrap();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run_with(&args(a), &path, &mut out, &mut err);
        let _ = std::fs::remove_dir_all(&dir);
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    fn preset_help() -> Help {
        crate::help::build(&Keymap::preset("ply"))
    }

    #[test]
    fn json_is_schema_1_with_every_row_of_the_help() {
        let (code, out, err) = keys("", &["--json"]);
        assert_eq!(code, 0, "{err}");
        let v: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
        assert_eq!(v["schema"], 1);
        assert_eq!(v["product"], "ply");
        let rows = v["keys"].as_array().unwrap();
        let help = preset_help();
        assert_eq!(rows.len(), help.rows().len());
        for (j, r) in rows.iter().zip(help.rows()) {
            assert_eq!(j["keys"], r.keys.as_str());
            assert_eq!(j["what"], r.what.as_str());
            assert_eq!(j["topic"], klug_help::topic_of(r));
            assert_eq!(j["section"], r.section.id());
            assert_eq!(j.as_object().unwrap().len(), 4);
        }
        // The built-in modes are there under their own topics.
        for topic in ["copy mode", "search", "clear all?", "clipboard read?"] {
            assert!(
                rows.iter()
                    .any(|j| j["topic"].as_str().unwrap().starts_with(topic)),
                "{topic}"
            );
        }
    }

    #[test]
    fn tsv_is_a_header_and_four_fields_a_row() {
        let (code, out, _) = keys("", &["--tsv"]);
        assert_eq!(code, 0);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], "keys\twhat\ttopic\tsection");
        assert_eq!(lines.len(), 1 + preset_help().rows().len());
        for l in &lines {
            assert_eq!(l.split('\t').count(), 4, "{l:?}");
        }
    }

    #[test]
    fn text_is_keys_what_and_topic() {
        let (code, out, _) = keys("", &[]);
        assert_eq!(code, 0);
        let help = preset_help();
        assert_eq!(out.lines().count(), help.rows().len());
        let first = out.lines().next().unwrap();
        assert!(first.starts_with("cmd+:, cmd+;  "), "{first}");
        assert!(first.ends_with("  (Type)"), "{first}");
        assert!(
            out.lines()
                .any(|l| l.starts_with("v ") && l.ends_with("(copy mode  cmd+g [)")),
            "{out}"
        );
    }

    /// What `[keys]` changes is what is printed: a new direct chord in its
    /// row, a group key under its group's topic, a preset swapped whole.
    #[test]
    fn the_configs_keys_are_the_ones_printed() {
        let before = keys("", &["--json"]).1;
        assert!(!before.contains("cmd+y"));
        let toml =
            "[keys]\n\"cmd+y\" = \"zoom\"\n[keys.modes.panes]\n\"Q\" = [\"zoom\", \"normal\"]\n";
        let (code, out, err) = keys(toml, &["--json"]);
        assert_eq!(code, 0, "{err}");
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        let rows = v["keys"].as_array().unwrap();
        // The row a key is in (it may share it: `cmd+z/y  zoom`).
        let row_of = |key: &str, topic: &str| {
            rows.iter()
                .find(|j| {
                    let keys = klug_help::expand_keys(j["keys"].as_str().unwrap());
                    keys.iter().any(|k| k == key) && j["topic"].as_str().unwrap().starts_with(topic)
                })
                .unwrap_or_else(|| panic!("no {key} row under {topic}"))
        };
        for (key, topic) in [("cmd+y", "other"), ("Q", "panes  cmd+p")] {
            let what = row_of(key, topic)["what"].as_str().unwrap();
            assert!(what.contains("zoom"), "{key}: {what}");
        }

        let zellij = keys("[keys]\npreset = \"zellij\"\n", &["--tsv"]).1;
        let want = crate::help::build(&Keymap::preset("zellij")).to_tsv();
        assert_eq!(zellij, want);
    }

    #[test]
    fn a_query_narrows_and_no_match_is_exit_1() {
        let all = preset_help().rows().len();
        let (code, out, _) = keys("", &["--tsv", "tab", "next"]);
        assert_eq!(code, 0);
        let n = out.lines().count() - 1;
        assert!(n > 0 && n < all, "{n} of {all}");
        assert!(out.lines().skip(1).all(|l| {
            let l = l.to_lowercase();
            l.contains("tab") && l.contains("next")
        }));
        // Query words may come before the format.
        assert_eq!(keys("", &["tab", "next", "--tsv"]).1, out);

        let (code, out, err) = keys("", &["--json", "qqxzzv"]);
        assert_eq!(code, 1);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["keys"].as_array().unwrap().len(), 0);
        assert!(err.contains("no key matches"), "{err}");
        let (code, out, _) = keys("", &["qqxzzv"]);
        assert_eq!((code, out.as_str()), (1, ""));
    }

    #[test]
    fn a_bad_option_is_exit_2() {
        for a in [&["--yaml"][..], &["-x"], &["--json", "--tsv"]] {
            let (code, out, err) = keys("", a);
            assert_eq!(code, 2, "{a:?}");
            assert!(out.is_empty(), "{a:?}");
            assert!(err.contains(USAGE), "{a:?}: {err}");
        }
        // `--` ends the options; a lone `-` is a word.
        assert_eq!(
            parse(&args(&["--", "--json"])),
            Ok(Some(Ask {
                format: Format::Text,
                query: "--json".into()
            }))
        );
        assert_eq!(keys("", &["--help"]).0, 0);
        assert_eq!(
            parse(&args(&["--json", "--json", "-"]))
                .unwrap()
                .unwrap()
                .query,
            "-"
        );
    }
}
