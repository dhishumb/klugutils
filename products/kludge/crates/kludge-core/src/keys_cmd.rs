//! `kludge keys <query|-> [--tab <t>] [-n 8] [--json]` (`kl keys`): the
//! keybindings and commands that match, from the key search
//! (`help_keys.rs`), no model. The `cli_out` contract: rows `key  what
//! (tab > section)` best first, `--json` `[{key, what, tab, section,
//! source, score}]`; exit 1 when nothing matches, 2 on a usage error.
//!
//! With no query, every key of the shipped reference (`keys.md`, one row
//! per binding line, in its order; `--tab` keeps one tab's): rows `key
//! what  (tab > section)`, `--tsv` [`klug_help::Help::to_tsv`], `--json`
//! [`klug_help::Help::to_json`] - `{"schema":1,"product":"kludge","keys":
//! [{keys, what, topic, section}]}`, `topic` the reference section's
//! title, `section` `type` for the Global keys and `product` for a tab's.
//! No store is opened.
//!
//! The store is opened directly (writable): a missing or stale `help/keys`
//! table is built here, once, in this process (as `kludge notes import`
//! writes notes); with no embedder the search is text only and says so
//! (`kludge: vectors unavailable: <reason>; text matches only`).

use std::sync::Arc;

use kludge_storage::{KvStore, VectorStore};

use crate::cli_out::{Args, Out, Usage};
use crate::help_keys::{self, KeyIndex};

/// The usage line and what it does.
pub(crate) const USAGE: &str = "kludge keys [<query|->] [--tab <t>] [-n 8] [--json|--tsv]\n\
Find a keybinding or command by what it does: rows key  what  (tab > section),\n\
best first, from the key reference, the guides and the CLI - no model.\n\
--tab keeps one tab's (editor e, git g, http h, cloud c, notes n, settings s,\n\
files f, global, cli); - reads the query from stdin. No query: every key, in\n\
the reference's order (--json {schema, product, keys}, --tsv the same rows).";

/// `kludge keys` has no verbs: its one usage, for the key search's own
/// entries and the completions.
pub(crate) const VERBS: &[(&str, &str)] = &[("keys", USAGE)];

/// Rows printed when `-n` is not given.
pub(crate) const DEFAULT_N: usize = 8;

/// The longest description a text row shows (`...` included).
const WHAT_CHARS: usize = 100;

/// A parsed `kludge keys`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeysCmd {
    pub query: String,
    /// A `[ui] tabs` key, `global`, `cli`, or a guide's name (lowercase).
    pub tab: Option<String>,
    pub n: usize,
    pub json: bool,
    /// `--tsv` (the dump only).
    pub tsv: bool,
}

impl KeysCmd {
    /// No query: the whole list.
    pub(crate) fn dump(&self) -> bool {
        self.query.is_empty()
    }
}

/// `args` after `keys` (pure: a usage error answers before any store).
pub(crate) fn parse(args: &[String]) -> Result<KeysCmd, Usage> {
    let mut a = Args::new(args);
    let json = a.flag(&["--json"]);
    let tsv = a.flag(&["--tsv"]);
    let tab = a.value(&["--tab", "-t"])?;
    let n = a.number(&["-n"], DEFAULT_N)?;
    if n == 0 {
        return Err(Usage("-n: at least 1".into()));
    }
    let words = a.positionals(0, usize::MAX)?;
    let query = if words.is_empty() {
        String::new()
    } else {
        let q = crate::stdin_query::query_words(&words)?;
        if q.trim().is_empty() {
            return Err(Usage("the query is empty".into()));
        }
        q
    };
    if json && tsv {
        return Err(Usage("--json and --tsv: one or the other".into()));
    }
    if tsv && !query.is_empty() {
        return Err(Usage("--tsv: only with no query (the whole list)".into()));
    }
    let tab = tab.map(|t| tab_filter(&t)).transpose()?;
    Ok(KeysCmd {
        query,
        tab,
        n,
        json,
        tsv,
    })
}

/// Every binding of the shipped reference as one [`klug_help::Help`]:
/// one row per `- \`key\` - what` line, in order, grouped by its `###`
/// section (the row's topic); the Global keys are [`Section::Type`], a
/// tab's [`Section::Product`]. `tab` (a `--tab` value) keeps that tab's
/// (`global`: the Global keys).
pub(crate) fn every_key(reference: &str, tab: Option<&str>) -> klug_help::Help {
    use crate::help_corpus::{GLOBAL_TOP, binding, reference_sections, tab_key_of_title};
    use klug_help::{Row, Section};
    let mut help = klug_help::Help::new("Kludge", "Space");
    for sec in reference_sections(reference) {
        let global = sec.top == GLOBAL_TOP;
        if let Some(t) = tab {
            let key = if global {
                Some("global")
            } else {
                tab_key_of_title(sec.top.trim_end_matches(" tab"))
            };
            if key != Some(t) {
                continue;
            }
        }
        for line in &sec.lines {
            let Some((keys, what)) = binding(line) else {
                continue;
            };
            help.push(Row {
                section: if global {
                    Section::Type
                } else {
                    Section::Product
                },
                group: sec.title.clone(),
                keys: keys.to_string(),
                what: what.to_string(),
            });
        }
    }
    help
}

/// The no-query form: [`every_key`] as text, TSV or JSON.
pub(crate) fn dump(reference: &str, cmd: &KeysCmd) -> Out {
    let help = every_key(reference, cmd.tab.as_deref());
    if help.is_empty() {
        return Out::failure(format!(
            "keys: no keys for --tab {}",
            cmd.tab.as_deref().unwrap_or("")
        ));
    }
    if cmd.tsv {
        let mut out = Out::default();
        out.stdout = help.to_tsv();
        return out;
    }
    if cmd.json {
        let mut out = Out::default();
        out.stdout = format!("{}\n", help.to_json("kludge"));
        return out;
    }
    let rows: Vec<Vec<String>> = help
        .rows()
        .into_iter()
        .map(|r| {
            vec![
                r.keys.clone(),
                cut(&r.what, WHAT_CHARS),
                format!("({})", klug_help::topic_of(r)),
            ]
        })
        .collect();
    let mut out = Out::default();
    out.stdout = ascii(&crate::cli_out::table(&rows));
    out
}

/// Non-ASCII characters as `-` (a terminal table stays aligned).
fn ascii(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c == '\n' || (c.is_ascii() && !c.is_ascii_control()) {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// `--tab`'s value as the filter: a tab's name or letter -> its `[ui]
/// tabs` key; `global` / `cli` / a guide's name as given.
pub(crate) fn tab_filter(t: &str) -> Result<String, Usage> {
    let low = t.trim().to_ascii_lowercase();
    for (key, title, letter, _) in crate::help_corpus::TAB_LINES {
        if low == *key || low == letter.to_string() || low == title.to_ascii_lowercase() {
            return Ok(key.to_string());
        }
    }
    match low.as_str() {
        "explorer" => return Ok("files".into()),
        "db" => return Ok("notes".into()),
        "global" | "cli" => return Ok(low),
        _ => {}
    }
    if KeyIndex::shipped()
        .entries
        .iter()
        .any(|e| e.tab.to_ascii_lowercase() == low)
    {
        return Ok(low);
    }
    Err(Usage(format!(
        "--tab: no tab `{t}` (editor e, git g, http h, cloud c, notes n, settings s, files f, \
global, cli)"
    )))
}

/// What `exec` searches with: the store and the embedder.
pub(crate) struct KeysEnv {
    pub kv: Arc<dyn KvStore>,
    pub vec: Arc<dyn VectorStore>,
    pub embedder: Arc<dyn kludge_kg::Embedder>,
}

/// The search: the table built when it is missing or stale, the query's
/// cosines, the ranking, `--tab`, `-n`.
pub(crate) fn exec(env: &KeysEnv, cmd: &KeysCmd) -> Out {
    let ix = KeyIndex::shipped();
    exec_over(env, &ix, cmd)
}

/// [`exec`] over `ix` (tests pass a small one).
pub(crate) fn exec_over(env: &KeysEnv, ix: &KeyIndex, cmd: &KeysCmd) -> Out {
    let cos = (|| {
        if let Some(why) = env.embedder.unavailable_reason() {
            return Err(why);
        }
        if help_keys::table_current(env.kv.as_ref(), env.embedder.as_ref(), ix).is_err() {
            help_keys::build_table(
                env.kv.as_ref(),
                env.vec.as_ref(),
                env.embedder.as_ref(),
                ix,
                &mut |_, _| {},
            )?;
        }
        help_keys::cosines(env.vec.as_ref(), env.embedder.as_ref(), &cmd.query)
    })();
    let hits = ix.rank(&cmd.query, cos.as_ref().ok());
    let picked: Vec<_> = hits
        .into_iter()
        .filter(|h| {
            let e = &ix.entries[h.entry];
            cmd.tab
                .as_deref()
                .is_none_or(|t| e.tab_key == Some(t) || e.tab.eq_ignore_ascii_case(t))
        })
        .take(cmd.n)
        .collect();
    let mut out = if picked.is_empty() {
        Out::failure(format!("keys: nothing matches `{}`", cmd.query))
    } else {
        let mut rows: Vec<Vec<String>> = Vec::new();
        let mut values: Vec<serde_json::Value> = Vec::new();
        for h in &picked {
            let e = &ix.entries[h.entry];
            rows.push(vec![e.key.clone(), cut(&e.what, WHAT_CHARS), e.place()]);
            values.push(serde_json::json!({
                "key": e.key,
                "what": e.what,
                "tab": e.tab,
                "section": e.section,
                "source": e.source,
                "score": (f64::from(h.score) * 1000.0).round() / 1000.0,
            }));
        }
        let text = ascii(&crate::cli_out::table(&rows));
        Out::data(cmd.json, serde_json::Value::Array(values), text)
    };
    if let Err(why) = &cos {
        out.notes
            .insert(0, format!("kludge: {}", help_keys::text_only_line(why)));
    }
    out
}

/// `s` on one line, cut to `max` characters (`...` included).
fn cut(s: &str, max: usize) -> String {
    let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= max {
        return one;
    }
    let mut t: String = one.chars().take(max.saturating_sub(3)).collect();
    t.push_str("...");
    t
}

/// `kludge keys ...`.
pub(crate) fn run(rt: tokio::runtime::Handle, args: &[String]) -> color_eyre::Result<()> {
    if matches!(
        args.first().map(String::as_str),
        Some("--help" | "-h" | "help")
    ) {
        println!("{USAGE}");
        return Ok(());
    }
    let mut cmd = match parse(args) {
        Ok(c) => c,
        Err(why) => return crate::cli_out::exit(Out::usage_error(USAGE, why).emit()),
    };
    if cmd.dump() {
        return crate::cli_out::exit(dump(crate::help_corpus::HELP_REFERENCE, &cmd).emit());
    }
    if let Err(out) =
        crate::stdin_query::resolve(&mut cmd.query, &mut crate::stdin_query::RealStdin)
    {
        return crate::cli_out::exit(out.emit());
    }
    let (config, warning) = crate::config_cmd::cli_config()?;
    if let Some(w) = warning {
        eprintln!("kludge: {w}");
    }
    let opened = crate::config_cmd::open_db()?;
    let client = Arc::new(kludge_agents::embeddings::EmbeddingClient::new(
        config.router.embeddings.clone(),
    ));
    let env = KeysEnv {
        kv: opened.kv.clone(),
        vec: opened.vec.clone(),
        embedder: kludge_agents::embeddings::KgEmbedder::shared(client, rt),
    };
    let ix = KeyIndex::shipped();
    if env.embedder.unavailable_reason().is_none()
        && help_keys::table_current(env.kv.as_ref(), env.embedder.as_ref(), &ix).is_err()
    {
        if let Ok((left, total)) = help_keys::pending(
            env.kv.as_ref(),
            env.vec.as_ref(),
            env.embedder.as_ref(),
            &ix,
        ) {
            eprintln!("kludge: {}", build_line(left, total));
        }
    }
    crate::cli_out::exit(exec(&env, &cmd).emit())
}

/// The line before a build: a fresh one (`left == total`) says it happens
/// once per release, a resumed one how much is left.
pub(crate) fn build_line(left: usize, total: usize) -> String {
    let table = help_keys::KEYS_TABLE;
    if left >= total {
        format!("keys: embedding the key index ({total} texts) into {table} - once per release")
    } else {
        format!("keys: resuming the key index: {left} of {total} texts left to embed into {table}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn the_arguments_parse() {
        let c = parse(&w("split the window --tab e -n 3 --json")).unwrap();
        assert_eq!(c.query, "split the window");
        assert_eq!(c.tab.as_deref(), Some("editor"));
        assert_eq!((c.n, c.json), (3, true));
        let c = parse(&w("gc")).unwrap();
        assert_eq!(
            (c.query.as_str(), c.tab, c.n, c.json),
            ("gc", None, DEFAULT_N, false)
        );
        assert_eq!(parse(&w("-")).unwrap().query, "-");
        assert_eq!(
            parse(&w("x --tab git")).unwrap().tab.as_deref(),
            Some("git")
        );
        assert_eq!(
            parse(&w("x --tab Global")).unwrap().tab.as_deref(),
            Some("global")
        );
        assert_eq!(
            parse(&w("x --tab cli")).unwrap().tab.as_deref(),
            Some("cli")
        );
        // No query: the dump; `--tsv` only there, never with `--json`.
        let c = parse(&w("")).unwrap();
        assert!(c.dump() && !c.json && !c.tsv);
        let c = parse(&w("--tsv --tab g")).unwrap();
        assert!(c.dump() && c.tsv);
        assert_eq!(c.tab.as_deref(), Some("git"));
        assert!(parse(&w("--json")).unwrap().json);
        for bad in [
            "--json --tsv",
            "gc --tsv",
            "x --nope",
            "x -n zero",
            "x -n 0",
            "x --tab zz",
            "a - b",
            "x --tab",
        ] {
            assert!(parse(&w(bad)).is_err(), "{bad}");
        }
    }

    /// The binding lines of the shipped `keys.md`.
    fn md_rows() -> Vec<&'static str> {
        crate::help_corpus::HELP_REFERENCE
            .lines()
            .filter(|l| l.starts_with("- `"))
            .collect()
    }

    /// `kludge keys --json` with no query: one JSON object, schema 1, a row
    /// per `keys.md` binding line in its order, the Global keys `type`,
    /// the tabs' `product`, each row's topic its `###` section.
    #[test]
    fn the_json_dump_is_every_line_of_keys_md() {
        let md = md_rows();
        let out = dump(
            crate::help_corpus::HELP_REFERENCE,
            &parse(&w("--json")).unwrap(),
        );
        assert_eq!(out.code(), 0);
        let v: serde_json::Value = serde_json::from_str(&out.stdout).expect("parses");
        assert_eq!(v["schema"], 1);
        assert_eq!(v["product"], "kludge");
        let keys = v["keys"].as_array().unwrap();
        assert_eq!(keys.len(), md.len(), "one row per `- \\`` line of keys.md");
        let first = &keys[0];
        assert_eq!(first["section"], "type");
        assert_eq!(first["topic"], "Global");
        let (k, what) = crate::help_corpus::binding(md[0]).unwrap();
        assert_eq!(
            (
                first["keys"].as_str().unwrap(),
                first["what"].as_str().unwrap()
            ),
            (k, what)
        );
        let last = keys.last().unwrap();
        assert_eq!(last["section"], "product");
        for row in keys {
            for f in ["keys", "what", "topic", "section"] {
                assert!(row[f].is_string(), "{f}: {row}");
            }
        }
        // The topics are the reference's section titles.
        assert!(
            keys.iter()
                .any(|r| r["topic"] == "Leader chords (every tab)")
        );
        assert!(
            keys.iter().any(|r| r["topic"] == "Git - review: diff"),
            "a tab's section"
        );
    }

    /// `--tsv` is the same rows after a header; the text form is one row
    /// per key too; `--tab` keeps one tab's.
    #[test]
    fn tsv_text_and_tab_dumps() {
        let reference = crate::help_corpus::HELP_REFERENCE;
        let md = md_rows();
        let tsv = dump(reference, &parse(&w("--tsv")).unwrap()).stdout;
        let lines: Vec<&str> = tsv.lines().collect();
        assert_eq!(lines[0], "keys\twhat\ttopic\tsection");
        assert_eq!(lines.len(), md.len() + 1);
        assert!(lines.iter().all(|l| l.split('\t').count() == 4), "{tsv}");
        let text = dump(reference, &parse(&w("")).unwrap()).stdout;
        assert_eq!(text.lines().count(), md.len());
        assert!(text.is_ascii());
        let git = every_key(reference, Some("git"));
        assert!(!git.is_empty());
        assert!(
            git.rows()
                .iter()
                .all(|r| r.section == klug_help::Section::Product)
        );
        let global = every_key(reference, Some("global"));
        assert!(
            global
                .rows()
                .iter()
                .all(|r| r.section == klug_help::Section::Type)
        );
        assert!(dump(reference, &parse(&w("--tab cli")).unwrap()).failed);
    }
}
