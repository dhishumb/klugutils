//! `kludge kg search | symbol | index | roots` - the code index from the
//! command line.
//!
//! `search`, `symbol` and `roots` open the store directly (SQLite in WAL
//! mode: reads never wait on a running server) and embed in this process
//! from `[router.embeddings]` (the bundled model loads here; ollama is a
//! request). `index` goes through the server when one runs
//! (`ClientMsg::KgIndex`: its shared index, its resident model, one
//! writer), else it indexes here. Every result also prints as JSON with
//! `--json`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use color_eyre::eyre::eyre;
use kludge_agents::index::{Hit, Index, IndexStats, canonical_root, is_under};
use kludge_ipc::KgIndexStats;
use kludge_kg::Symbol;
use serde_json::json;

use crate::chat::STALE_INDEX_LINE;

/// Hits `search` prints when `--k` is not given.
const DEFAULT_K: usize = 10;

/// A parsed `kludge kg` command.
#[derive(Debug, Clone, PartialEq)]
enum KgCmd {
    Help,
    Search {
        query: String,
        repo: Option<PathBuf>,
        k: usize,
        json: bool,
    },
    Symbol {
        name: String,
        repo: Option<PathBuf>,
        json: bool,
    },
    Index {
        /// `None` = `--all`.
        root: Option<PathBuf>,
        reset: bool,
        json: bool,
    },
    Roots {
        json: bool,
    },
}

/// What a command prints: stdout, notes for stderr, and whether it
/// failed (exit 1).
#[derive(Debug, Default)]
struct Out {
    stdout: String,
    notes: Vec<String>,
    failed: bool,
}

/// Run `kludge kg <args>`.
pub fn run(rt: tokio::runtime::Handle, args: &[String]) -> color_eyre::Result<()> {
    let cwd = std::env::current_dir()?;
    let cmd = match parse(args, &cwd) {
        Ok(c) => c,
        Err(e) => {
            print_help();
            return Err(eyre!("kg: {e}"));
        }
    };
    let out = match cmd {
        KgCmd::Help => {
            print_help();
            return Ok(());
        }
        KgCmd::Index { root, reset, json } if crate::server::server_running() => {
            let roots = root.into_iter().collect();
            index_out(&crate::client::kg_index(roots, reset)?, json)
        }
        cmd => {
            let index = open_index(rt)?;
            match cmd {
                KgCmd::Search {
                    query,
                    repo,
                    k,
                    json,
                } => search_out(&index, &query, repo.as_deref(), k, json),
                KgCmd::Symbol { name, repo, json } => {
                    symbol_out(&index, &name, repo.as_deref(), json)
                }
                KgCmd::Index { root, reset, json } => {
                    let roots: Vec<PathBuf> = root.into_iter().collect();
                    let runs =
                        run_index(&index, &roots, reset).map_err(|e| eyre!("kg index: {e}"))?;
                    let mut out = index_out(&runs, json);
                    if index.needs_rebuild() {
                        out.notes.push(STALE_INDEX_LINE.into());
                    }
                    out
                }
                KgCmd::Roots { json } => roots_out(&index, json),
                KgCmd::Help => unreachable!(),
            }
        }
    };
    for n in &out.notes {
        eprintln!("kludge: {n}");
    }
    print!("{}", out.stdout);
    if out.failed {
        return Err(eyre!("kg: a root failed - see above"));
    }
    Ok(())
}

/// The index over the store this command opens, embedding through
/// `[router.embeddings]` in this process.
fn open_index(rt: tokio::runtime::Handle) -> color_eyre::Result<Index> {
    let (config, warning) = crate::config_cmd::cli_config()?;
    if let Some(w) = warning {
        eprintln!("kludge: {w}");
    }
    let opened = crate::config_cmd::open_db()?;
    let client = Arc::new(kludge_agents::embeddings::EmbeddingClient::new(
        config.router.embeddings.clone(),
    ));
    let index = Index::new(
        opened.kv.clone(),
        opened.vec.clone(),
        kludge_agents::embeddings::KgEmbedder::shared(client, rt),
        config.coder.index.clone(),
    );
    index.set_search_exclude(&config.search.exclude);
    Ok(index)
}

/// `args` after `kg`; paths resolved against `cwd` (the server's cwd is
/// not the user's).
fn parse(args: &[String], cwd: &Path) -> Result<KgCmd, String> {
    let sub = args.first().map(String::as_str);
    let rest = args.get(1..).unwrap_or(&[]);
    let mut json = false;
    let mut repo: Option<PathBuf> = None;
    let mut k: Option<usize> = None;
    let mut all = false;
    let mut reset = false;
    let mut pos: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i].as_str();
        match a {
            "--json" => json = true,
            "--all" => all = true,
            "--reset" => reset = true,
            "--repo" | "--k" | "-k" => {
                let v = rest
                    .get(i + 1)
                    .ok_or_else(|| format!("{a} needs a value"))?;
                if a == "--repo" {
                    repo = Some(canonical_root(&cwd.join(v)));
                } else {
                    k = Some(
                        v.parse()
                            .ok()
                            .filter(|n| *n > 0)
                            .ok_or_else(|| format!("{a}: not a positive number: {v}"))?,
                    );
                }
                i += 1;
            }
            s if s.starts_with("--") => return Err(format!("unknown flag `{s}`")),
            s => pos.push(s),
        }
        i += 1;
    }
    let no = |what: &str, ok: bool| {
        if ok {
            Ok(())
        } else {
            Err(format!("{what} does not apply to `{}`", sub.unwrap_or("")))
        }
    };
    match sub {
        None | Some("--help") | Some("-h") | Some("help") => Ok(KgCmd::Help),
        Some("search") => {
            no("--all / --reset", !all && !reset)?;
            if pos.is_empty() {
                return Err("search needs a query".into());
            }
            Ok(KgCmd::Search {
                query: pos.join(" "),
                repo,
                k: k.unwrap_or(DEFAULT_K),
                json,
            })
        }
        Some("symbol") => {
            no("--all / --reset / --k", !all && !reset && k.is_none())?;
            match pos.as_slice() {
                [name] => Ok(KgCmd::Symbol {
                    name: name.to_string(),
                    repo,
                    json,
                }),
                _ => Err("symbol needs one name (or path#name)".into()),
            }
        }
        Some("index") => {
            no("--repo / --k", repo.is_none() && k.is_none())?;
            let root = match (all, pos.as_slice()) {
                (true, []) => None,
                (true, _) => return Err("index: a path or --all, not both".into()),
                (false, []) => Some(canonical_root(cwd)),
                (false, [p]) => Some(canonical_root(&cwd.join(p))),
                (false, _) => return Err("index: one path (or --all)".into()),
            };
            Ok(KgCmd::Index { root, reset, json })
        }
        Some("roots") => {
            no(
                "only --json",
                !all && !reset && repo.is_none() && k.is_none() && pos.is_empty(),
            )?;
            Ok(KgCmd::Roots { json })
        }
        Some(other) => Err(format!("unknown subcommand `{other}`")),
    }
}

/// The wire copy of a run's stats.
fn wire_stats(s: &IndexStats) -> KgIndexStats {
    KgIndexStats {
        files_walked: s.files_walked as u64,
        files_indexed: s.files_indexed as u64,
        files_skipped: s.files_skipped as u64,
        chunks_added: s.chunks_added as u64,
        chunks_removed: s.chunks_removed as u64,
        symbols: s.symbols as u64,
        edges: s.edges as u64,
        elapsed_ms: s.elapsed_ms as u64,
    }
}

/// Index `roots` (every root, [`Index::all_roots`], when empty) after
/// emptying the index when `reset`: one result per root. The server's
/// `KgIndex` handler and the no-server CLI both run this. Blocks on
/// the embedder: never on a runtime thread or under the chat lock.
pub(crate) fn run_index(
    index: &Index,
    roots: &[PathBuf],
    reset: bool,
) -> Result<Vec<(PathBuf, Result<KgIndexStats, String>)>, String> {
    // Read before a reset empties the list of indexed roots.
    let roots = if roots.is_empty() {
        index.all_roots()
    } else {
        roots.to_vec()
    };
    if reset {
        index.clear()?;
    }
    Ok(index
        .index_all(&roots, &|_, _| {})
        .into_iter()
        .map(|(root, res)| (root, res.map(|s| wire_stats(&s))))
        .collect())
}

fn json_text(v: &serde_json::Value) -> String {
    let mut s = serde_json::to_string_pretty(v).unwrap_or_default();
    s.push('\n');
    s
}

/// `kg search`: hybrid hits, best first.
fn search_out(index: &Index, query: &str, repo: Option<&Path>, k: usize, json: bool) -> Out {
    let mut out = Out::default();
    if index.needs_rebuild() {
        out.notes.push(STALE_INDEX_LINE.into());
    }
    let res = index.search_where(query, k, k * 4, &|h: &Hit| {
        repo.is_none_or(|r| is_under(&h.abs_path(), r))
    });
    let hits = match res {
        Ok(h) => h,
        Err(e) => {
            out.notes.push(format!("search failed: {e}"));
            out.failed = true;
            return out;
        }
    };
    if json {
        let rows: Vec<serde_json::Value> = hits
            .iter()
            .map(|h| {
                json!({
                    "repo": h.repo_root,
                    "path": h.path,
                    "start": h.start_line,
                    "end": h.end_line,
                    "symbol": h.symbol,
                    "kind": h.kind,
                    "score": h.score,
                    "snippet": h.snippet,
                })
            })
            .collect();
        out.stdout = json_text(&serde_json::Value::Array(rows));
    } else if hits.is_empty() {
        out.notes
            .push("no hits - index a root first (kludge kg index)".into());
    } else {
        for h in &hits {
            out.stdout.push_str(crate::chat::search_row(h).trim_start());
            out.stdout.push('\n');
        }
    }
    out
}

/// `kg symbol`: the symbols named `name` (exact qualname, exact name,
/// then a prefix; `path#name` narrows to a file).
fn symbol_out(index: &Index, name: &str, repo: Option<&Path>, json: bool) -> Out {
    let mut out = Out::default();
    let repo_s = repo.map(|r| r.display().to_string());
    let syms: Vec<Symbol> = index.symbol(repo_s.as_deref(), name);
    if json {
        out.stdout = json_text(&serde_json::to_value(&syms).unwrap_or_default());
        return out;
    }
    if syms.is_empty() {
        out.notes.push(format!("no symbol `{name}`"));
        return out;
    }
    for s in &syms {
        let repo_name = Path::new(&s.repo)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&s.repo);
        out.stdout.push_str(&format!(
            "{}  {repo_name}/{}:{}-{}\n",
            kludge_agents::index::kind_label(Some(s.kind.as_str()), &s.qualname),
            s.path,
            s.start,
            s.end
        ));
        if !s.signature.is_empty() {
            out.stdout.push_str(&format!("    {}\n", s.signature));
        }
    }
    out
}

/// `kg index`: one line (or JSON object) per root.
fn index_out(runs: &[(PathBuf, Result<KgIndexStats, String>)], json: bool) -> Out {
    let mut out = Out::default();
    out.failed = runs.iter().any(|(_, r)| r.is_err());
    if runs.is_empty() {
        out.notes
            .push("nothing to index: no root indexed yet and no [coder.index] roots".into());
    }
    if json {
        let rows: Vec<serde_json::Value> = runs
            .iter()
            .map(|(root, r)| match r {
                Ok(s) => json!({
                    "root": root,
                    "files_indexed": s.files_indexed,
                    "chunks_added": s.chunks_added,
                    "chunks_removed": s.chunks_removed,
                    "symbols": s.symbols,
                    "edges": s.edges,
                    "elapsed_ms": s.elapsed_ms,
                }),
                Err(e) => json!({ "root": root, "error": e }),
            })
            .collect();
        out.stdout = json_text(&serde_json::Value::Array(rows));
        return out;
    }
    for (root, r) in runs {
        match r {
            Ok(s) => out.stdout.push_str(&format!(
                "indexed {}: {} file(s) ({} skipped, {} walked); {} chunk(s) added, {} removed; {} symbol(s), {} edge(s); {} ms\n",
                root.display(),
                s.files_indexed,
                s.files_skipped,
                s.files_walked,
                s.chunks_added,
                s.chunks_removed,
                s.symbols,
                s.edges,
                s.elapsed_ms
            )),
            Err(e) => out
                .stdout
                .push_str(&format!("failed {}: {e}\n", root.display())),
        }
    }
    out
}

/// `kg roots`: what `--all` covers - the indexed roots, then the
/// configured ones not indexed yet.
fn roots_out(index: &Index, json: bool) -> Out {
    let mut out = Out::default();
    let indexed = index.indexed_roots();
    let rows: Vec<(PathBuf, bool)> = index
        .all_roots()
        .into_iter()
        .map(|r| {
            let ix = indexed.contains(&r);
            (r, ix)
        })
        .collect();
    if json {
        let v: Vec<serde_json::Value> = rows
            .iter()
            .map(|(r, ix)| json!({ "root": r, "indexed": ix }))
            .collect();
        out.stdout = json_text(&serde_json::Value::Array(v));
        return out;
    }
    if rows.is_empty() {
        out.notes
            .push("no roots: nothing indexed and no [coder.index] roots".into());
    }
    for (r, ix) in &rows {
        out.stdout.push_str(&format!(
            "{}  {}\n",
            r.display(),
            if *ix {
                "indexed"
            } else {
                "configured, not indexed yet"
            }
        ));
    }
    if index.needs_rebuild() {
        out.notes.push(STALE_INDEX_LINE.into());
    }
    out
}

fn print_help() {
    eprintln!(
        "kludge kg - the code index from the command line\n\
         \n\
         USAGE:\n  \
             kludge kg search <query> [--repo <root>] [--k n] [--json]\n      \
                 Hybrid search (vectors, full text, the symbols the query names),\n      \
                 best first: `score  repo/path:start-end  kind qualname`. --repo\n      \
                 keeps the hits under one root; --k how many (default 10).\n  \
             kludge kg symbol <name|path#name> [--repo <root>] [--json]\n      \
                 Where a symbol is declared: exact qualname, else exact name, else\n      \
                 a prefix; `path#name` narrows to files ending in `path`.\n  \
             kludge kg index [<path>|--all] [--reset] [--json]\n      \
                 Index a root (default: this directory) or every root (--all: the\n      \
                 indexed ones and [coder.index] roots); --reset empties the index\n      \
                 first. Through the server when one runs, else here.\n  \
             kludge kg roots [--json]\n      \
                 What --all covers.\n\
         \n\
         search / symbol / roots read the store directly and embed in this\n\
         process from [router.embeddings] (the bundled model loads here)."
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use kludge_config::CoderIndexConfig;

    fn tmp(tag: &str) -> PathBuf {
        crate::search::test_dir(tag)
    }

    fn index_over(dir: &Path, cfg: CoderIndexConfig) -> Index {
        let db = Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap());
        Index::new(db.clone(), db, Arc::new(kludge_kg::HashEmbedder), cfg)
    }

    fn repo(tag: &str) -> PathBuf {
        let r = tmp(tag);
        std::fs::write(
            r.join("users.py"),
            "class UserRepo:\n    \"\"\"Rows of users.\"\"\"\n\n    def find(self, uid):\n        return self.rows[uid]\n\n\ndef load_user(uid):\n    return UserRepo().find(uid)\n",
        )
        .unwrap();
        std::fs::write(
            r.join("main.py"),
            "from users import load_user\n\n\ndef main():\n    print(load_user(1))\n",
        )
        .unwrap();
        canonical_root(&r)
    }

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_subcommands_parse() {
        let cwd = canonical_root(&tmp("kg-parse"));
        assert_eq!(
            parse(
                &args(&["search", "load", "user", "--k", "3", "--json"]),
                &cwd
            )
            .unwrap(),
            KgCmd::Search {
                query: "load user".into(),
                repo: None,
                k: 3,
                json: true
            }
        );
        assert_eq!(
            parse(&args(&["symbol", "users.py#find", "--repo", "."]), &cwd).unwrap(),
            KgCmd::Symbol {
                name: "users.py#find".into(),
                repo: Some(cwd.clone()),
                json: false
            }
        );
        assert_eq!(
            parse(&args(&["index"]), &cwd).unwrap(),
            KgCmd::Index {
                root: Some(cwd.clone()),
                reset: false,
                json: false
            }
        );
        assert_eq!(
            parse(&args(&["index", "--all", "--reset"]), &cwd).unwrap(),
            KgCmd::Index {
                root: None,
                reset: true,
                json: false
            }
        );
        assert_eq!(
            parse(&args(&["roots"]), &cwd).unwrap(),
            KgCmd::Roots { json: false }
        );
        assert_eq!(parse(&args(&[]), &cwd).unwrap(), KgCmd::Help);
        for bad in [
            &["search"][..],
            &["search", "x", "--k", "0"],
            &["symbol"],
            &["symbol", "a", "b"],
            &["index", "a", "--all"],
            &["index", "--k", "3"],
            &["roots", "x"],
            &["nope"],
            &["search", "x", "--bogus"],
        ] {
            assert!(parse(&args(bad), &cwd).is_err(), "{bad:?}");
        }
    }

    /// `search --json` over a fixture store: the plan's shape, the
    /// definition a query names first; `symbol` finds it by name and by
    /// `path#name`; the text row carries the symbol.
    #[test]
    fn search_and_symbol_over_a_fixture_store() {
        let r = repo("kg-fixture");
        let ix = index_over(&tmp("kg-store"), CoderIndexConfig::default());
        let runs = run_index(&ix, std::slice::from_ref(&r), false).unwrap();
        let st = runs[0].1.as_ref().unwrap();
        assert!(st.symbols >= 3 && st.files_indexed == 2, "{st:?}");

        let out = search_out(&ix, "load_user", None, 5, true);
        assert!(!out.failed && out.notes.is_empty(), "{:?}", out.notes);
        let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
        let first = &v[0];
        for key in [
            "repo", "path", "start", "end", "symbol", "kind", "score", "snippet",
        ] {
            assert!(first.get(key).is_some(), "{key} in {first}");
        }
        assert_eq!(first["symbol"], "load_user");
        assert_eq!(first["kind"], "function");
        assert_eq!(first["path"], "users.py");
        assert_eq!(first["repo"], r.display().to_string());

        let text = search_out(&ix, "load_user", Some(&r), 5, false).stdout;
        let line = text.lines().next().unwrap();
        let name = r.file_name().unwrap().to_str().unwrap();
        assert!(
            line.contains(&format!("{name}/users.py:")) && line.ends_with("function load_user"),
            "{line}"
        );
        // Another root filters everything away.
        let other = canonical_root(&tmp("kg-other"));
        assert_eq!(
            search_out(&ix, "load_user", Some(&other), 5, false).stdout,
            ""
        );

        let s = symbol_out(&ix, "UserRepo.find", None, true);
        let v: serde_json::Value = serde_json::from_str(&s.stdout).unwrap();
        assert_eq!(v[0]["qualname"], "UserRepo.find");
        assert_eq!(v[0]["kind"], "method");
        assert_eq!(v[0]["path"], "users.py");
        let s = symbol_out(&ix, "users.py#find", None, false).stdout;
        assert!(s.starts_with("method UserRepo.find  "), "{s}");
        assert!(s.contains("def find(self, uid)"), "{s}");
        assert!(
            symbol_out(&ix, "main.py#find", None, false)
                .stdout
                .is_empty()
        );
    }

    /// `index` on a temp root, `--all` with a configured root, `roots`,
    /// and the 4.x line while the index is stale.
    #[test]
    fn index_all_and_the_stale_line() {
        let a = repo("kg-a");
        let b = repo("kg-b");
        let cfg = CoderIndexConfig {
            roots: vec![b.display().to_string()],
            ..Default::default()
        };
        let ix = index_over(&tmp("kg-all"), cfg);
        let out = index_out(
            &run_index(&ix, std::slice::from_ref(&a), false).unwrap(),
            false,
        );
        assert!(
            out.stdout.starts_with(&format!("indexed {}:", a.display())),
            "{}",
            out.stdout
        );
        let roots = roots_out(&ix, false).stdout;
        assert!(
            roots.contains(&format!("{}  indexed", a.display())),
            "{roots}"
        );
        assert!(
            roots.contains(&format!("{}  configured, not indexed yet", b.display())),
            "{roots}"
        );

        // `--all`: the indexed root and the configured one, in that order.
        let runs = run_index(&ix, &[], false).unwrap();
        let got: Vec<&PathBuf> = runs.iter().map(|(r, _)| r).collect();
        assert_eq!(got, vec![&a, &b]);
        assert!(runs.iter().all(|(_, r)| r.is_ok()));
        let v: serde_json::Value = serde_json::from_str(&index_out(&runs, true).stdout).unwrap();
        for key in [
            "root",
            "files_indexed",
            "chunks_added",
            "chunks_removed",
            "symbols",
            "edges",
            "elapsed_ms",
        ] {
            assert!(v[1].get(key).is_some(), "{key}");
        }
        assert_eq!(v[0]["chunks_added"], 0, "a no-change re-index adds nothing");
        assert!(!ix.needs_rebuild());
        assert!(
            search_out(&ix, "load_user", None, 3, false)
                .notes
                .is_empty()
        );

        // An index without the 5.x version is stale: search says so.
        let stale_dir = tmp("kg-stale");
        let store =
            Arc::new(kludge_storage::SqliteStore::open(stale_dir.join("kludge.db")).unwrap());
        let sx = Index::new(
            store.clone(),
            store.clone(),
            Arc::new(kludge_kg::HashEmbedder),
            CoderIndexConfig::default(),
        );
        run_index(&sx, std::slice::from_ref(&a), false).unwrap();
        kludge_storage::KvStore::delete(store.as_ref(), "kg/meta", b"index_version").unwrap();
        assert!(sx.needs_rebuild());
        assert_eq!(
            search_out(&sx, "load_user", None, 3, false).notes,
            vec![STALE_INDEX_LINE.to_string()]
        );
        // `--reset` re-cuts it.
        run_index(&sx, &[], true).unwrap();
        assert!(!sx.needs_rebuild());
    }
}
