//! `kludge kg search | symbol | show | neighbourhood | why | index | roots
//! | hub | deps | links` - the code index from the command line.
//!
//! Everything but `index` opens the store directly (SQLite in WAL
//! mode: reads never wait on a running server) and embed in this process
//! from `[router.embeddings]` (the bundled model loads here; ollama is a
//! request). `index` goes through the server when one runs
//! (`ClientMsg::KgIndex`: its shared index, its resident model, one
//! writer), else it indexes here. Every result also prints as JSON with
//! `--json`. The `*_out` functions build the text and the JSON value
//! together (`Out::value`); `--json` picks which one prints.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use color_eyre::eyre::eyre;
use kludge_agents::index::{Hit, Index, IndexStats, canonical_root, is_under};
use kludge_ipc::KgIndexStats;
use kludge_kg::Symbol;
use serde_json::json;

// The `--json` switch and the stdout / stderr split (the shared CLI
// contract; `kg` keeps its own `kludge: ` prefix on the notes).
use crate::cli_out::{Args, Out, Usage, json_text};

/// The line while the index is incomplete: a re-embed in progress (the
/// store's record: the same numbers as `kludge server status`), else the
/// upgrade line while it is an older build's.
fn stale_note(index: &Index) -> Option<String> {
    crate::chat::index_note(index)
}

/// Hits `search` prints when `--k` is not given.
const DEFAULT_K: usize = 10;
/// Tokens `neighbourhood` packs when `--budget` is not given (Copilot's
/// 8k window leaves about this much for retrieved context).
const DEFAULT_BUDGET: usize = 2000;
/// Mentioning notes `why` lists (the chat's `!why` too).
pub(crate) const WHY_NOTES: usize = 5;
/// `uses` edges `why` lists each way (the chat's `!why` too).
pub(crate) const WHY_USES: usize = 8;
/// Commits `why` lists.
const WHY_COMMITS: usize = 8;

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
    Neighbourhood {
        text: String,
        /// 0 = no cap.
        budget: usize,
        k: Option<usize>,
        repo: Option<PathBuf>,
        json: bool,
    },
    Why {
        target: String,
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
    /// `None` = `--all`.
    Hub {
        root: Option<PathBuf>,
        json: bool,
    },
    Deps {
        json: bool,
    },
    Links {
        target: String,
        json: bool,
    },
}

/// The Notes tab's code-link table: `repo \0 path \0 symbol` -> JSON
/// `[{id, title, line}]` (K2 section 2; written by the Notes tab).
const CODE_LINKS_TABLE: &str = "notes/code_links";

/// Run `kludge kg <args>`.
pub fn run(rt: tokio::runtime::Handle, args: &[String]) -> color_eyre::Result<()> {
    let cwd = std::env::current_dir()?;
    // `show` follows the `cli_out` contract (exit 0 / 1 / 2, notes as
    // they are); a usage error answers before the store opens.
    if let Some(verb @ "show") = args.first().map(String::as_str) {
        if args[1..].iter().any(|a| a == "--help" || a == "-h") {
            eprintln!("{}", usage_of(verb));
            return Ok(());
        }
        let mut cmd = match parse_verb(verb, &args[1..], &cwd) {
            Ok(c) => c,
            Err(u) => return crate::cli_out::exit(usage(verb, u).emit()),
        };
        let stdin = &mut crate::stdin_query::RealStdin;
        if let Err(out) = crate::stdin_query::resolve(&mut cmd.target, stdin) {
            return crate::cli_out::exit(out.emit());
        }
        let env = KgEnv::open()?;
        return crate::cli_out::exit(exec(&env, cmd).emit());
    }
    let mut cmd = match parse(args, &cwd) {
        Ok(c) => c,
        // 7.1: `-` with other words is a usage error (exit 2), as for
        // every verb that reads its query from stdin.
        Err(e) if e == crate::stdin_query::DASH_NOT_ALONE => {
            return crate::cli_out::exit(
                Out::usage_error(&help_text(), format_args!("kg: {e}")).emit(),
            );
        }
        Err(e) => {
            print_help();
            return Err(eyre!("kg: {e}"));
        }
    };
    if let Err(out) = stdin_query(&mut cmd, &mut crate::stdin_query::RealStdin) {
        return crate::cli_out::exit(out.emit());
    }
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
            let (index, kv) = open_index(rt)?;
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
                KgCmd::Neighbourhood {
                    text,
                    budget,
                    k,
                    repo,
                    json,
                } => neighbourhood_out(&index, &text, budget, k, repo.as_deref(), json),
                KgCmd::Why { target, repo, json } => {
                    why_out(&index, &target, repo.as_deref(), json)
                }
                KgCmd::Index { root, reset, json } => {
                    let roots: Vec<PathBuf> = root.into_iter().collect();
                    let runs =
                        run_index(&index, &roots, reset).map_err(|e| eyre!("kg index: {e}"))?;
                    let mut out = index_out(&runs, json);
                    out.notes.extend(stale_note(&index));
                    out
                }
                KgCmd::Roots { json } => roots_out(&index, json),
                KgCmd::Hub { root, json } => hub_out(&index, root.as_deref(), json),
                KgCmd::Deps { json } => deps_out(&index, json),
                KgCmd::Links { target, json } => links_out(kv.as_ref(), &target, json),
                KgCmd::Help => unreachable!(),
            }
        }
    };
    // A failure is its stderr line(s) and exit 1 - never an eyre report
    // on top.
    for n in stderr_lines(&out) {
        eprintln!("{n}");
    }
    print!("{}", out.stdout);
    crate::cli_out::exit(out.code())
}

/// What `kg` prints on stderr for `out`: each note with the `kludge: `
/// prefix (`kludge: vectors unavailable: <reason>; text matches only`).
fn stderr_lines(out: &Out) -> Vec<String> {
    out.notes.iter().map(|n| format!("kludge: {n}")).collect()
}

/// The index over the store this command opens, embedding through
/// `[router.embeddings]` in this process, and the store. Prints only to
/// stderr.
fn open_index(
    rt: tokio::runtime::Handle,
) -> color_eyre::Result<(Index, Arc<dyn kludge_storage::KvStore>)> {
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
    Ok((index, opened.kv.clone()))
}

/// `search -` / `symbol -`: the query from `input` (7.1, `stdin_query`),
/// before the store opens.
fn stdin_query(
    cmd: &mut KgCmd,
    input: &mut dyn crate::stdin_query::QueryInput,
) -> Result<(), Out> {
    match cmd {
        KgCmd::Search { query, .. } => crate::stdin_query::resolve(query, input),
        KgCmd::Symbol { name, .. } => crate::stdin_query::resolve(name, input),
        _ => Ok(()),
    }
}

/// `args` after `kg`; paths resolved against `cwd` (the server's cwd is
/// not the user's).
fn parse(args: &[String], cwd: &Path) -> Result<KgCmd, String> {
    let sub = args.first().map(String::as_str);
    let rest = args.get(1..).unwrap_or(&[]);
    let mut json = false;
    let mut repo: Option<PathBuf> = None;
    let mut k: Option<usize> = None;
    let mut budget: Option<usize> = None;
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
            "--repo" | "--k" | "-k" | "--budget" => {
                let v = rest
                    .get(i + 1)
                    .ok_or_else(|| format!("{a} needs a value"))?;
                if a == "--repo" {
                    repo = Some(canonical_root(&cwd.join(v)));
                } else if a == "--budget" {
                    budget = Some(
                        v.parse()
                            .map_err(|_| format!("{a}: not a number of tokens: {v}"))?,
                    );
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
    if budget.is_some() && !matches!(sub, Some("neighbourhood" | "neighborhood")) {
        return Err(format!(
            "--budget does not apply to `{}`",
            sub.unwrap_or("")
        ));
    }
    match sub {
        None | Some("--help") | Some("-h") | Some("help") => Ok(KgCmd::Help),
        Some("neighbourhood" | "neighborhood") => {
            no("--all / --reset", !all && !reset)?;
            if pos.is_empty() {
                return Err("neighbourhood needs a question".into());
            }
            Ok(KgCmd::Neighbourhood {
                text: pos.join(" "),
                budget: budget.unwrap_or(DEFAULT_BUDGET),
                k,
                repo,
                json,
            })
        }
        Some("why") => {
            no("--all / --reset / --k", !all && !reset && k.is_none())?;
            match pos.as_slice() {
                [t] => Ok(KgCmd::Why {
                    target: t.to_string(),
                    repo,
                    json,
                }),
                _ => Err("why needs one symbol (or repo:path#symbol)".into()),
            }
        }
        Some("search") => {
            no("--all / --reset", !all && !reset)?;
            if pos.is_empty() {
                return Err("search needs a query".into());
            }
            // 7.1: `-` alone reads the query from stdin (`stdin_query`).
            let words: Vec<String> = pos.iter().map(|w| w.to_string()).collect();
            Ok(KgCmd::Search {
                query: crate::stdin_query::query_words(&words).map_err(|u| u.0)?,
                repo,
                k: k.unwrap_or(DEFAULT_K),
                json,
            })
        }
        Some("symbol") => {
            no("--all / --reset / --k", !all && !reset && k.is_none())?;
            if pos.len() > 1 && pos.contains(&crate::stdin_query::STDIN) {
                return Err(crate::stdin_query::DASH_NOT_ALONE.into());
            }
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
        Some("hub") => {
            no(
                "--reset / --repo / --k",
                !reset && repo.is_none() && k.is_none(),
            )?;
            let root = match (all, pos.as_slice()) {
                (true, []) => None,
                (true, _) => return Err("hub: a root or --all, not both".into()),
                (false, []) => Some(canonical_root(cwd)),
                (false, [p]) => Some(canonical_root(&cwd.join(p))),
                (false, _) => return Err("hub: one root (or --all)".into()),
            };
            Ok(KgCmd::Hub { root, json })
        }
        Some("deps") => {
            no(
                "only --json",
                !all && !reset && repo.is_none() && k.is_none() && pos.is_empty(),
            )?;
            Ok(KgCmd::Deps { json })
        }
        Some("links") => {
            no(
                "only --json",
                !all && !reset && repo.is_none() && k.is_none(),
            )?;
            match pos.as_slice() {
                [t] => Ok(KgCmd::Links {
                    target: t.to_string(),
                    json,
                }),
                _ => Err("links needs one target: <repo:path#symbol>".into()),
            }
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
        files_same_content: s.files_same_content as u64,
        excluded_dirs: s.skipped.excluded_dirs as u64,
        excluded_files: s.skipped.excluded_files as u64,
        too_large: s.skipped.too_large as u64,
        binary: s.skipped.binary as u64,
        secret: s.skipped.secret as u64,
        generated: s.skipped.generated as u64,
    }
}

/// The wire stats' reasons back as the index's counts (for their line).
fn skip_counts(s: &KgIndexStats) -> kludge_kg::SkipCounts {
    kludge_kg::SkipCounts {
        excluded_dirs: s.excluded_dirs as usize,
        excluded_files: s.excluded_files as usize,
        too_large: s.too_large as usize,
        binary: s.binary as usize,
        secret: s.secret as usize,
        generated: s.generated as usize,
        unreadable: 0,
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
    run_index_with(index, roots, reset, &|root| index.index_repo(root))
}

/// [`run_index`] with each root's run made by `run` (the server: its
/// index queue, one run at a time with every other).
pub(crate) fn run_index_with(
    index: &Index,
    roots: &[PathBuf],
    reset: bool,
    run: &dyn Fn(&std::path::Path) -> Result<kludge_agents::index::IndexStats, String>,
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
    Ok(roots
        .iter()
        .map(|r| {
            let root = kludge_agents::index::canonical_root(r);
            let res = run(&root).map(|s| wire_stats(&s));
            (root, res)
        })
        .collect())
}

/// One `kg search` text row: `fused  repo/path:start-end  kind qualname`
/// (the snippet's first line for a window). The fused score is the one
/// the list is ordered by (the cosine is in `--json`'s `score`).
fn search_row(h: &Hit) -> String {
    let tail = h.symbol_label().unwrap_or_else(|| {
        h.snippet
            .split('\n')
            .next()
            .unwrap_or("")
            .trim()
            .chars()
            .take(120)
            .collect()
    });
    format!("{:.3}  {}/{}  {tail}", h.fused, h.repo_name(), h.location())
}

/// A hit as JSON (`kg search --json`).
fn hit_json(h: &Hit) -> serde_json::Value {
    json!({
        "repo": h.repo_root,
        "path": h.path,
        "start": h.start_line,
        "end": h.end_line,
        "symbol": h.symbol,
        "kind": h.kind,
        "symbol_lines": h.symbol_lines,
        "score": h.score,
        "fused": h.fused,
        "snippet": h.snippet,
    })
}

/// `kg search`: hybrid hits, best first (by the fused score).
pub(crate) fn search_out(
    index: &Index,
    query: &str,
    repo: Option<&Path>,
    k: usize,
    json: bool,
) -> Out {
    let mut out = Out::default();
    out.notes.extend(stale_note(index));
    // A failed embed still answers with the full-text matches, and
    // says so on stderr (exit 0).
    let res = index.search_where_or_text(query, k, k * 4, &|h: &Hit| {
        repo.is_none_or(|r| is_under(&h.abs_path(), r))
    });
    let (hits, text_only) = match res {
        Ok(s) => {
            if let Some(e) = &s.vectors_unavailable {
                out.notes.push(kludge_kg::vectors_unavailable_line(e));
            }
            (s.hits, s.vectors_unavailable.is_some())
        }
        Err(e) => {
            out.notes.push(format!("search failed: {e}"));
            out.failed = true;
            return out;
        }
    };
    // A text-only answer marks every row `"vectors": false`.
    out.value = serde_json::Value::Array(
        hits.iter()
            .map(|h| {
                let mut v = hit_json(h);
                if text_only {
                    v["vectors"] = json!(false);
                }
                v
            })
            .collect(),
    );
    if hits.is_empty() && !json {
        out.notes
            .push("no hits - index a root first (kludge kg index)".into());
    }
    let text: String = hits.iter().map(|h| search_row(h) + "\n").collect();
    out.print(json, text)
}

/// `kg symbol`: the symbols named `name` (exact qualname, exact name,
/// then a prefix; `path#name` narrows to a file).
fn symbol_out(index: &Index, name: &str, repo: Option<&Path>, json: bool) -> Out {
    let mut out = Out::default();
    let repo_s = repo.map(|r| r.display().to_string());
    let syms: Vec<Symbol> = index.symbol(repo_s.as_deref(), name);
    out.value = serde_json::to_value(&syms).unwrap_or_default();
    if syms.is_empty() && !json {
        out.notes.push(format!("no symbol `{name}`"));
    }
    let mut text = String::new();
    for s in &syms {
        text.push_str(&format!(
            "{}  {}/{}:{}-{}\n",
            kludge_agents::index::kind_label(Some(s.kind.as_str()), &s.qualname),
            repo_label(&s.repo),
            s.path,
            s.start,
            s.end
        ));
        if !s.signature.is_empty() {
            text.push_str(&format!("    {}\n", s.signature));
        }
    }
    out.print(json, text)
}

/// `kg neighbourhood`: the question's graph neighbourhood packed to
/// `budget` tokens (0 = no cap) - the sections, then `-- N left out, per
/// repo: api 3, web 2`; JSON: `Neighbourhood::to_json` plus `packed`.
fn neighbourhood_out(
    index: &Index,
    text: &str,
    budget: usize,
    k: Option<usize>,
    repo: Option<&Path>,
    json: bool,
) -> Out {
    let mut out = Out::default();
    out.notes.extend(stale_note(index));
    let mut opts = kludge_kg::NeighbourhoodOpts {
        repo: repo.map(|r| r.display().to_string()),
        ..Default::default()
    };
    if let Some(k) = k {
        opts.top_k = k;
    }
    let n = match index.neighbourhood(text, &opts) {
        Ok(n) => n,
        Err(e) => {
            out.notes.push(format!("neighbourhood failed: {e}"));
            out.failed = true;
            return out;
        }
    };
    if let Some(e) = &n.vectors_unavailable {
        out.notes.push(kludge_kg::vectors_unavailable_line(e));
    }
    let packed = n.pack(budget);
    let mut v = n.to_json();
    v["packed"] = serde_json::to_value(&packed).unwrap_or_default();
    out.value = v;
    if n.hits.is_empty() && n.notes.is_empty() && !json {
        out.notes
            .push("nothing found - index a root first (kludge kg index)".into());
    }
    let mut body = packed.text();
    let per: Vec<String> = packed
        .per_repo
        .iter()
        .map(|(r, c)| format!("{r} {c}"))
        .collect();
    body.push_str(&format!(
        "-- {} left out, per repo: {}  (~{} tokens{})\n",
        packed.left_out,
        if per.is_empty() {
            "none".to_string()
        } else {
            per.join(", ")
        },
        packed.tokens,
        if budget > 0 {
            format!(" of {budget}")
        } else {
            String::new()
        }
    ));
    out.print(json, body)
}

/// One commit `git log -S` found.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Commit {
    pub sha: String,
    pub subject: String,
    pub date: String,
}

/// `git -C <root> log -S<name>`: the commits that added or removed the
/// name, newest first (8). Blocks: the CLI process, or a worker. kludge's
/// own helper, so no child env.
pub(crate) fn commits_naming(root: &Path, name: &str) -> Result<Vec<Commit>, String> {
    git_log(root, &[&format!("-S{name}")])
}

/// `git -C <root> log -- <rel>`: the commits touching the file, newest
/// first (8). Blocks, like [`commits_naming`].
pub(crate) fn commits_touching(root: &Path, rel: &str) -> Result<Vec<Commit>, String> {
    git_log(root, &["--", rel])
}

/// `git log` with `tail` after the card's format options.
fn git_log(root: &Path, tail: &[&str]) -> Result<Vec<Commit>, String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "log",
            "--oneline",
            "-n",
            &WHY_COMMITS.to_string(),
            "--date=short",
            "--format=%h%x09%s%x09%ad",
        ])
        .args(tail)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("git: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(err.lines().next().unwrap_or("git log failed").to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut p = l.splitn(3, '\t');
            Some(Commit {
                sha: p.next()?.to_string(),
                subject: p.next()?.to_string(),
                date: p.next().unwrap_or("").to_string(),
            })
        })
        .collect())
}

/// `repo_name/path#qualname` of an edge end (the file itself without `#`).
fn node_label(id: &kludge_kg::SymbolId) -> String {
    let base = format!("{}/{}", repo_label(&id.repo), id.path);
    if id.qualname.is_empty() {
        base
    } else {
        format!("{base}#{}", id.qualname)
    }
}

/// `label` then each item, the first on the label's line, the rest under
/// it (the card's 14-column hanging indent).
fn card_rows(label: &str, items: &[String]) -> String {
    let mut s = String::new();
    let lead = format!("  {:<12}", format!("{label}:"));
    if items.is_empty() {
        s.push_str(&format!("{lead}-\n"));
    }
    for (i, it) in items.iter().enumerate() {
        if i == 0 {
            s.push_str(&format!("{lead}{it}\n"));
        } else {
            s.push_str(&format!("{:14}{it}\n", ""));
        }
    }
    s
}

/// The `why` card for one symbol, and its JSON.
pub(crate) fn why_card(
    w: &kludge_kg::WhyData,
    commits: &Result<Vec<Commit>, String>,
) -> (String, serde_json::Value) {
    let s = &w.symbol;
    let mut text = format!(
        "why {}  ({}/{}:{}-{}, {})\n",
        s.qualname,
        repo_label(&s.repo),
        s.path,
        s.start,
        s.end,
        s.kind.as_str()
    );
    let decisions: Vec<String> = w
        .decisions
        .iter()
        .map(|d| {
            format!(
                "{}  (line {})  [[{}]]",
                d.title,
                d.line,
                kludge_kg::code_links::link_text(&d.repo, &d.path, &d.symbol)
            )
        })
        .collect();
    text.push_str(&card_rows("decisions", &decisions));
    let notes: Vec<String> = w
        .notes
        .iter()
        .map(|n| format!("{}  (mentions {})", n.title, s.name))
        .collect();
    text.push_str(&card_rows("notes", &notes));
    let used_by: Vec<String> = w
        .used_by
        .iter()
        .map(|e| format!("{} ({})", node_label(&e.src), e.w))
        .collect();
    text.push_str(&card_rows("used by", &used_by));
    let uses: Vec<String> = w
        .uses
        .iter()
        .map(|e| format!("{} ({})", node_label(&e.dst), e.w))
        .collect();
    text.push_str(&card_rows("uses", &uses));
    text.push_str(&card_rows("git", &git_items(commits)));
    let edge = |e: &kludge_kg::Edge| {
        json!({
            "src": node_label(&e.src),
            "dst": node_label(&e.dst),
            "w": e.w,
        })
    };
    let value = json!({
        "symbol": s,
        "decisions": w.decisions,
        "notes": w.notes,
        "used_by": w.used_by.iter().map(edge).collect::<Vec<_>>(),
        "uses": w.uses.iter().map(edge).collect::<Vec<_>>(),
        "commits": commits.as_ref().ok(),
        "git_error": commits.as_ref().err(),
    });
    (text, value)
}

/// The card's `git:` items: `sha  subject  (date)`, or the error.
fn git_items(commits: &Result<Vec<Commit>, String>) -> Vec<String> {
    match commits {
        Ok(c) => c
            .iter()
            .map(|c| format!("{}  {}  ({})", c.sha, c.subject, c.date))
            .collect(),
        Err(e) => vec![format!("({e})")],
    }
}

/// The chat's `!why <path>` card: [`why_card`]'s rows over a file, an
/// edge as `from -> to (w)` (the file's own end by its qualname).
pub(crate) fn why_file_card(
    w: &kludge_kg::WhyFileData,
    commits: &Result<Vec<Commit>, String>,
) -> String {
    let n = w.symbols.len();
    let mut text = format!(
        "why {}/{}  ({n} symbol{})\n",
        repo_label(&w.repo),
        w.rel,
        if n == 1 { "" } else { "s" }
    );
    let decisions: Vec<String> = w
        .decisions
        .iter()
        .map(|d| {
            format!(
                "{}  (line {})  [[{}]]",
                d.title,
                d.line,
                kludge_kg::code_links::link_text(&d.repo, &d.path, &d.symbol)
            )
        })
        .collect();
    text.push_str(&card_rows("decisions", &decisions));
    let notes: Vec<String> = w
        .notes
        .iter()
        .map(|m| format!("{}  (mentions {})", m.title, w.term))
        .collect();
    text.push_str(&card_rows("notes", &notes));
    let used_by: Vec<String> = w
        .used_by
        .iter()
        .map(|e| format!("{} -> {} ({})", node_label(&e.src), e.dst.qualname, e.w))
        .collect();
    text.push_str(&card_rows("used by", &used_by));
    let uses: Vec<String> = w
        .uses
        .iter()
        .map(|e| format!("{} -> {} ({})", e.src.qualname, node_label(&e.dst), e.w))
        .collect();
    text.push_str(&card_rows("uses", &uses));
    text.push_str(&card_rows("git", &git_items(commits)));
    text
}

/// The symbols `target` names (`name`, `path#name` or
/// `repo:path#name`): [`Index::symbol`] (exact qualname, exact name, then
/// a prefix), narrowed by `repo` (a canonical root) and by the target's
/// repo name. `kg why`, `kg show` and their completion resolve with it.
pub(crate) fn resolve_symbols(index: &Index, target: &str, repo: Option<&Path>) -> Vec<Symbol> {
    let (repo_name, path, symbol) = parse_code_target(target);
    let query = if symbol.is_empty() {
        path.to_string()
    } else if path.is_empty() {
        symbol.to_string()
    } else {
        format!("{path}#{symbol}")
    };
    let repo_s = repo.map(|r| r.display().to_string());
    index
        .symbol(repo_s.as_deref(), &query)
        .into_iter()
        .filter(|s| repo_name.is_none_or(|r| repo_label(&s.repo).eq_ignore_ascii_case(r)))
        .collect()
}

/// `kg why`: the card for a symbol (`name`, `path#name` or
/// `repo:path#name`) - the notes linking it, the notes naming it, its
/// `uses` both ways, `git log -S` on its name. Several symbols match: the
/// candidates, and exit 1.
pub(crate) fn why_out(index: &Index, target: &str, repo: Option<&Path>, json: bool) -> Out {
    let mut out = Out::default();
    let found = resolve_symbols(index, target, repo);
    match found.as_slice() {
        [] => {
            out.notes.push(format!("why: no symbol `{target}`"));
            out.failed = true;
            out.value = json!({ "error": format!("no symbol `{target}`"), "candidates": [] });
            let t = String::new();
            out.print(json, t)
        }
        [one] => {
            let w = index.why(one, WHY_NOTES, WHY_USES);
            let commits = commits_naming(Path::new(&one.repo), &one.name);
            let (text, value) = why_card(&w, &commits);
            out.value = value;
            out.print(json, text)
        }
        many => {
            let cands: Vec<String> = many
                .iter()
                .map(|s| format!("{}:{}#{}", repo_label(&s.repo), s.path, s.qualname))
                .collect();
            out.notes.push(format!(
                "why: `{target}` names {} symbols - say which: repo:path#qualname",
                many.len()
            ));
            out.failed = true;
            out.value = json!({ "error": "ambiguous", "candidates": cands });
            let text: String = cands.iter().map(|c| format!("  {c}\n")).collect();
            out.print(json, text)
        }
    }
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
                    "files_walked": s.files_walked,
                    "files_same_content": s.files_same_content,
                    "skipped": {
                        "excluded_dirs": s.excluded_dirs,
                        "excluded_files": s.excluded_files,
                        "too_large": s.too_large,
                        "binary": s.binary,
                        "secret": s.secret,
                        "generated": s.generated,
                    },
                }),
                Err(e) => json!({ "root": root, "error": e }),
            })
            .collect();
        out.stdout = json_text(&serde_json::Value::Array(rows));
        return out;
    }
    for (root, r) in runs {
        match r {
            Ok(s) => {
                out.stdout.push_str(&format!(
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
                ));
                let kept_out = skip_counts(s).line();
                if !kept_out.is_empty() || s.files_same_content > 0 {
                    out.stdout.push_str(&format!(
                        "  kept out: {}{}\n",
                        if kept_out.is_empty() {
                            "nothing"
                        } else {
                            &kept_out
                        },
                        if s.files_same_content > 0 {
                            format!(
                                "; {} touched, same content (not re-embedded)",
                                s.files_same_content
                            )
                        } else {
                            String::new()
                        }
                    ));
                }
            }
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
    out.notes.extend(stale_note(index));
    out
}

/// `5m ago` for a unix-seconds stamp.
fn indexed_ago(ts: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let s = (now - ts).max(0);
    match s {
        0..=59 => format!("{s}s ago"),
        60..=3599 => format!("{}m ago", s / 60),
        3600..=86_399 => format!("{}h ago", s / 3600),
        _ => format!("{}d ago", s / 86_400),
    }
}

/// The root's last path component (`api` for `/r/api`).
pub(crate) fn repo_label(root: &str) -> &str {
    Path::new(root)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(root)
}

/// `kg hub`: one repo's hub (or every one), as text or the struct.
fn hub_out(index: &Index, root: Option<&Path>, json: bool) -> Out {
    let mut out = Out::default();
    let hubs: Vec<kludge_kg::RepoHub> = match root {
        Some(r) => index.hub(r).into_iter().collect(),
        None => index.hubs(),
    };
    out.value = match root {
        Some(_) => hubs
            .first()
            .map(|h| serde_json::to_value(h).unwrap_or_default())
            .unwrap_or(serde_json::Value::Null),
        None => serde_json::to_value(&hubs).unwrap_or_default(),
    };
    if hubs.is_empty() {
        out.notes.push(match root {
            Some(r) => format!(
                "no hub for {} - index it (kludge kg index {})",
                r.display(),
                r.display()
            ),
            None => "no hubs - index a root first (kludge kg index)".into(),
        });
        out.failed = root.is_some();
    }
    let mut text = String::new();
    for (i, h) in hubs.iter().enumerate() {
        if i > 0 {
            text.push('\n');
        }
        text.push_str(&hub_text(index, h));
    }
    out.print(json, text)
}

/// A hub as text: the header, then one section per part.
fn hub_text(index: &Index, h: &kludge_kg::RepoHub) -> String {
    use kludge_kg::{DEPENDS, SymbolId};
    let mut s = format!("{}  {}\n", h.name, h.root);
    if let Some(p) = &h.package {
        s.push_str(&format!("  package: {p}\n"));
    }
    s.push_str(&format!(
        "  {} symbol(s), {} chunk(s), indexed {}\n",
        h.symbols,
        h.chunks,
        indexed_ago(h.indexed_at)
    ));
    if !h.languages.is_empty() {
        s.push_str("languages:\n");
        for (l, f, n) in &h.languages {
            s.push_str(&format!("  {l:<12} {f:>5} file(s) {n:>8} line(s)\n"));
        }
    }
    if !h.layout.is_empty() {
        s.push_str("layout:\n");
        for l in &h.layout {
            s.push_str(&format!("  {l}\n"));
        }
    }
    if !h.entry_points.is_empty() {
        s.push_str("entry points:\n");
        for (p, l) in &h.entry_points {
            s.push_str(&format!("  {p}  {l}\n"));
        }
    }
    if !h.deps.is_empty() {
        s.push_str("dependencies:\n");
        for d in &h.deps {
            s.push_str(&format!(
                "  {}{}  {}  ({})\n",
                d.name,
                d.version
                    .as_deref()
                    .map(|v| format!(" {v}"))
                    .unwrap_or_default(),
                d.kind,
                d.manifest
            ));
        }
    }
    let me = SymbolId::repo_node(&h.root);
    let on: Vec<String> = index
        .edges_out(&me, DEPENDS)
        .into_iter()
        .map(|e| repo_label(&e.dst.repo).to_string())
        .collect();
    let by: Vec<String> = index
        .edges_in(&me, DEPENDS)
        .into_iter()
        .map(|e| repo_label(&e.src.repo).to_string())
        .collect();
    if !on.is_empty() {
        s.push_str(&format!("depends on: {}\n", on.join(", ")));
    }
    if !by.is_empty() {
        s.push_str(&format!("depended on by: {}\n", by.join(", ")));
    }
    s
}

/// `kg deps`: every `depends` edge, `from -> to`.
fn deps_out(index: &Index, json: bool) -> Out {
    let mut out = Out::default();
    let edges = index.depends_edges();
    out.value = serde_json::Value::Array(
        edges
            .iter()
            .map(|e| {
                json!({
                    "from": e.src.repo,
                    "to": e.dst.repo,
                    "from_name": repo_label(&e.src.repo),
                    "to_name": repo_label(&e.dst.repo),
                })
            })
            .collect(),
    );
    if edges.is_empty() && !json {
        out.notes.push(
            "no dependencies between indexed repos (a dependency is one when it names another repo's package)"
                .into(),
        );
    }
    let text: String = edges
        .iter()
        .map(|e| {
            format!(
                "{} -> {}  ({} -> {})\n",
                repo_label(&e.src.repo),
                repo_label(&e.dst.repo),
                e.src.repo,
                e.dst.repo
            )
        })
        .collect();
    out.print(json, text)
}

/// `repo:path#symbol` (the repo and the symbol optional): the repo is a
/// prefix before the first `/` ending in `:`, with no `.` and no space.
/// The chat's `!why` parses with it too.
pub(crate) fn parse_code_target(t: &str) -> (Option<&str>, &str, &str) {
    let t = t.trim().trim_start_matches("[[").trim_end_matches("]]");
    let (head, symbol) = t.split_once('#').unwrap_or((t, ""));
    let first = head.split('/').next().unwrap_or(head);
    match first.split_once(':') {
        Some((r, _)) if !r.is_empty() && !r.contains('.') && !r.contains(' ') => {
            (Some(r), &head[r.len() + 1..], symbol)
        }
        _ => (None, head, symbol),
    }
}

/// Whether two repo-relative paths name the same file: equal, or one
/// ends with `/` + the other.
fn same_path(a: &str, b: &str) -> bool {
    a == b || a.ends_with(&format!("/{b}")) || b.ends_with(&format!("/{a}"))
}

/// `kg links`: the notes linking to `target` (`notes/code_links`): the
/// rows with its path (by suffix) and repo (a link written without one
/// matches any), and its symbol - or, for a file, every link into it.
fn links_out(kv: &dyn kludge_storage::KvStore, target: &str, json: bool) -> Out {
    #[derive(serde::Deserialize)]
    struct Row {
        id: String,
        #[serde(default)]
        title: String,
        #[serde(default)]
        line: u64,
    }
    let mut out = Out::default();
    let (repo, path, symbol) = parse_code_target(target);
    if path.is_empty() {
        out.notes
            .push(format!("links: no path in `{target}` (repo:path#symbol)"));
        out.failed = true;
        return out;
    }
    let mut found: Vec<(String, String, String, Row)> = Vec::new();
    for (k, v) in kv.iter_prefix(CODE_LINKS_TABLE, b"").unwrap_or_default() {
        let key = String::from_utf8_lossy(&k);
        let mut parts = key.split('\0');
        let (Some(r), Some(p), Some(s)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let repo_ok = r.is_empty() || repo.is_none_or(|q| q == r);
        let sym_ok = symbol.is_empty() || s == symbol;
        if !(repo_ok && sym_ok && same_path(p, path)) {
            continue;
        }
        let Ok(rows) = serde_json::from_slice::<Vec<Row>>(&v) else {
            continue;
        };
        for row in rows {
            found.push((r.to_string(), p.to_string(), s.to_string(), row));
        }
    }
    found.sort_by(|a, b| a.3.title.cmp(&b.3.title).then(a.3.line.cmp(&b.3.line)));
    if json {
        let rows: Vec<serde_json::Value> = found
            .iter()
            .map(|(r, p, s, row)| {
                json!({
                    "id": row.id,
                    "title": row.title,
                    "line": row.line,
                    "repo": r,
                    "path": p,
                    "symbol": s,
                })
            })
            .collect();
        out.stdout = json_text(&serde_json::Value::Array(rows));
        return out;
    }
    if found.is_empty() {
        out.notes.push(format!("no notes link to {target}"));
    }
    for (r, p, s, row) in &found {
        let to = match (r.is_empty(), s.is_empty()) {
            (true, true) => p.clone(),
            (true, false) => format!("{p}#{s}"),
            (false, true) => format!("{r}:{p}"),
            (false, false) => format!("{r}:{p}#{s}"),
        };
        out.stdout.push_str(&format!(
            "{}  (line {})  {}  -> [[{to}]]\n",
            row.title, row.line, row.id
        ));
    }
    out
}

/// An embedder for an index that only looks symbols up (`kg show`, shell
/// completion): [`Index::symbol`] never embeds, so neither the config nor
/// a model is read for one.
struct NoEmbedder;

impl kludge_kg::Embedder for NoEmbedder {
    fn embed(&self, _: &str) -> Result<Vec<f32>, String> {
        Err("a lookup index does not embed".into())
    }
    fn embed_if_resident(&self, text: &str) -> Result<Vec<f32>, String> {
        self.embed(text)
    }
    fn is_resident(&self) -> bool {
        false
    }
    fn unavailable_reason(&self) -> Option<String> {
        Some("a lookup index does not embed".into())
    }
}

/// An [`Index`] over `kv` / `vec` for symbol lookups only (no embedder,
/// the default index config).
pub(crate) fn lookup_index(
    kv: Arc<dyn kludge_storage::KvStore>,
    vec: Arc<dyn kludge_storage::VectorStore>,
) -> Index {
    Index::new(
        kv,
        vec,
        Arc::new(NoEmbedder),
        kludge_config::CoderIndexConfig::default(),
    )
}

/// A parsed `kg show` (the `cli_out` contract's verb in `kg`).
#[derive(Debug, Clone, PartialEq)]
struct ShowCmd {
    target: String,
    /// `--repo`, canonical.
    repo: Option<PathBuf>,
    /// `--notes`.
    notes: bool,
    json: bool,
}

/// `kludge kg <verb> <args>` for the `cli_out` verbs (`show`), parsed
/// (pure; `--repo` resolved against `cwd`).
fn parse_verb(verb: &str, args: &[String], cwd: &Path) -> Result<ShowCmd, Usage> {
    if verb != "show" {
        return Err(Usage(format!("unknown verb `{verb}`")));
    }
    let mut a = Args::new(args);
    let json = a.flag(&["--json"]);
    let notes = a.flag(&["--notes"]);
    let repo = a.value(&["--repo"])?.map(|v| canonical_root(&cwd.join(v)));
    let mut pos = a.positionals(1, usize::MAX)?;
    if pos.len() > 1 {
        // 7.1: `-` (the target on stdin) stands alone.
        crate::stdin_query::query_words(&pos)?;
        return Err(Usage(format!("unexpected `{}`", pos[1])));
    }
    let target = pos.remove(0);
    Ok(ShowCmd {
        target,
        repo,
        notes,
        json,
    })
}

/// A usage error of `verb` (exit 2, its help on stderr).
fn usage(verb: &str, u: Usage) -> Out {
    Out::usage_error(usage_of(verb), format_args!("kg {verb}: {u}"))
}

/// What `kg show` runs against: the store (opened directly) and a lookup
/// index over it.
pub(crate) struct KgEnv {
    pub kv: Arc<dyn kludge_storage::KvStore>,
    pub index: Index,
}

impl KgEnv {
    /// Over an opened store.
    pub(crate) fn over(
        kv: Arc<dyn kludge_storage::KvStore>,
        vec: Arc<dyn kludge_storage::VectorStore>,
    ) -> Self {
        Self {
            index: lookup_index(kv.clone(), vec),
            kv,
        }
    }

    fn open() -> color_eyre::Result<Self> {
        let opened = crate::config_cmd::open_db()?;
        Ok(Self::over(opened.kv.clone(), opened.vec.clone()))
    }
}

/// `kludge kg <verb> <args>` over `env` (a usage error is exit 2 with the
/// verb's help; `--repo` against this process's cwd); `run` does the same
/// in two steps.
#[cfg(test)]
pub(crate) fn run_verb(env: &KgEnv, args: &[String]) -> Out {
    let verb = args.first().map(String::as_str).unwrap_or("");
    let cwd = std::env::current_dir().unwrap_or_default();
    match parse_verb(verb, args.get(1..).unwrap_or(&[]), &cwd) {
        Ok(cmd) => exec(env, cmd),
        Err(u) => usage(verb, u),
    }
}

/// Run a parsed `kg show`: none -> exit 1; several -> the candidates
/// (`repo:path#qualname`) and exit 1; one -> [`show_out`].
fn exec(env: &KgEnv, cmd: ShowCmd) -> Out {
    let found = resolve_symbols(&env.index, &cmd.target, cmd.repo.as_deref());
    match found.as_slice() {
        [] => {
            let mut out = Out::failure(format!("kg show: no symbol `{}`", cmd.target));
            out.value = json!({ "error": format!("no symbol `{}`", cmd.target), "candidates": [] });
            out.print(cmd.json, String::new())
        }
        [one] => show_out(env.kv.as_ref(), one, cmd.notes, cmd.json),
        many => {
            let cands: Vec<String> = many
                .iter()
                .map(|s| format!("{}:{}#{}", repo_label(&s.repo), s.path, s.qualname))
                .collect();
            let mut out = Out::failure(format!(
                "kg show: `{}` names {} symbols - say which: repo:path#qualname",
                cmd.target,
                many.len()
            ));
            out.value = json!({ "error": "ambiguous", "candidates": cands });
            let text: String = cands.iter().map(|c| format!("  {c}\n")).collect();
            out.print(cmd.json, text)
        }
    }
}

/// Lines `start..=end` (1-based) of `text`, each as in the file (a last
/// line without one gets a newline), and how many there were.
fn line_range(text: &str, start: u32, end: u32) -> (String, u32) {
    let mut out = String::new();
    let mut got = 0;
    for (i, line) in text.split_inclusive('\n').enumerate() {
        let n = i as u32 + 1;
        if n > end {
            break;
        }
        if n >= start {
            out.push_str(line);
            got += 1;
        }
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    (out, got)
}

/// The notes linking `sym` (`notes/code_links`, as `kg why` reads them:
/// links to the symbol, then to its file), each with whether it links
/// the file.
fn linking_notes(
    kv: &dyn kludge_storage::KvStore,
    sym: &Symbol,
) -> Vec<(kludge_kg::code_links::LinkRef, bool)> {
    use kludge_kg::code_links;
    let rows = code_links::rows_from(kv.iter_prefix(code_links::TABLE, b"").unwrap_or_default());
    let repo = repo_label(&sym.repo);
    let on_file = code_links::lookup(&rows, repo, &sym.path, None);
    code_links::lookup(&rows, repo, &sym.path, Some((&sym.name, &sym.qualname)))
        .into_iter()
        .map(|r| {
            let file = on_file.contains(&r);
            (r, file)
        })
        .collect()
}

/// `kg show` for one symbol: its indexed lines from disk on stdout, the
/// location on stderr; `notes` appends the linking notes' titles.
fn show_out(kv: &dyn kludge_storage::KvStore, sym: &Symbol, notes: bool, json: bool) -> Out {
    let file = Path::new(&sym.repo).join(&sym.path);
    let where_ = format!(
        "{}/{}:{}-{}  {}",
        repo_label(&sym.repo),
        sym.path,
        sym.start,
        sym.end,
        kludge_agents::index::kind_label(Some(sym.kind.as_str()), &sym.qualname)
    );
    let text = match std::fs::read(&file) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) => {
            return Out::failure(format!(
                "kg show: {where_}: cannot read {}: {e}",
                file.display()
            ));
        }
    };
    let (source, got) = line_range(&text, sym.start, sym.end);
    let mut notes_err: Vec<String> = Vec::new();
    if !json {
        notes_err.push(where_);
    }
    let want = sym.end.saturating_sub(sym.start) + 1;
    if got < want {
        notes_err.push(format!(
            "kg show: the file has changed since it was indexed ({got} of {want} lines) - kludge kg index"
        ));
    }
    let mut value = json!({
        "repo": sym.repo,
        "path": sym.path,
        "file": file.display().to_string(),
        "start": sym.start,
        "end": sym.end,
        "kind": sym.kind.as_str(),
        "name": sym.name,
        "qualname": sym.qualname,
        "signature": sym.signature,
        "source": source,
    });
    let mut text = source;
    if notes {
        let found = linking_notes(kv, sym);
        let target = format!("{}:{}#{}", repo_label(&sym.repo), sym.path, sym.qualname);
        if found.is_empty() {
            notes_err.push(format!("kg show: no notes link to {target}"));
        } else {
            text.push_str(&format!("\n-- notes linking {target}:\n"));
            for (r, on_file) in &found {
                let what = if *on_file { ", the file" } else { "" };
                text.push_str(&format!("  {}  (line {}{what})\n", r.title, r.line));
            }
        }
        value["notes"] = serde_json::Value::Array(
            found
                .iter()
                .map(|(r, on_file)| {
                    json!({ "id": r.id, "title": r.title, "line": r.line, "file": on_file })
                })
                .collect(),
        );
    }
    notes_err
        .into_iter()
        .fold(Out::data(json, value, text), Out::note)
}

fn print_help() {
    eprintln!("{}", help_text());
}

/// Every `kg` subcommand and its usage lines (`kludge kg --help`, a
/// verb's usage error, shell completion's verb list).
pub(crate) const VERBS: &[(&str, &str)] = &[
    (
        "search",
        "kludge kg search <query|-> [--repo <root>] [--k n] [--json]\n\
         Hybrid search (vectors, full text, the symbols the query names),\n\
         best first: `score  repo/path:start-end  kind qualname`. --repo\n\
         keeps the hits under one root; --k how many (default 10).",
    ),
    (
        "symbol",
        "kludge kg symbol <name|path#name|-> [--repo <root>] [--json]\n\
         Where a symbol is declared: exact qualname, else exact name, else\n\
         a prefix; `path#name` narrows to files ending in `path`.",
    ),
    (
        "show",
        "kludge kg show <name|path#name|repo:path#symbol|-> [--notes] [--repo <root>] [--json]\n\
         The symbol's source: exactly the lines the index holds for it, read\n\
         from disk (its location on stderr). --notes appends the titles of\n\
         the notes linking it. Several matches: the candidates, exit 1.",
    ),
    (
        "neighbourhood",
        "kludge kg neighbourhood <text> [--budget <tokens>] [--k n] [--repo <root>] [--json]\n\
         What the graph knows around a question, packed to a token budget\n\
         (default 2000; 0 = no cap), cheapest first: decision notes, other\n\
         notes, one signature per symbol, each repo's hub, then the code.\n\
         Ends with `-- N left out, per repo: ...`. --k: code hits (8).",
    ),
    (
        "why",
        "kludge kg why <symbol|repo:path#symbol> [--repo <root>] [--json]\n\
         Why a symbol is the way it is: the notes linking it, the notes\n\
         naming it, what uses it and what it uses, and `git log -S` on its\n\
         name. Several matches: the candidates, exit 1.",
    ),
    (
        "index",
        "kludge kg index [<path>|--all] [--reset] [--json]\n\
         Index a root (default: this directory) or every root (--all: the\n\
         indexed ones and [coder.index] roots); --reset empties the index\n\
         first. Through the server when one runs, else here.",
    ),
    ("roots", "kludge kg roots [--json]\nWhat --all covers."),
    (
        "hub",
        "kludge kg hub [<root>|--all] [--json]\n\
         A repo's hub (default: this directory's root): languages, layout,\n\
         entry points, the manifests' dependencies, who depends on it.",
    ),
    (
        "deps",
        "kludge kg deps [--json]\n\
         Every `depends` edge: a repo whose dependency is another indexed\n\
         repo's package.",
    ),
    (
        "links",
        "kludge kg links <repo:path#symbol> [--json]\n\
         The notes linking there (`[[repo:path#symbol]]`; the repo and the\n\
         symbol optional - a file lists every link into it).",
    ),
];

/// Subcommand `verb`'s usage lines.
pub(crate) fn usage_of(verb: &str) -> &'static str {
    VERBS
        .iter()
        .find(|(v, _)| *v == verb)
        .map_or("", |(_, u)| u)
}

/// `kludge kg --help`: every subcommand's usage from [`VERBS`].
fn help_text() -> String {
    let mut s = String::from("kludge kg - the code index from the command line\n\nUSAGE:");
    for (_, u) in VERBS {
        for line in u.lines() {
            s.push('\n');
            s.push_str(if line.starts_with("kludge kg") {
                "  "
            } else {
                "      "
            });
            s.push_str(line);
        }
    }
    s.push_str(
        "\n\nEverything but index reads the store directly; search and\n\
         neighbourhood embed in this process from [router.embeddings] (the\n\
         bundled model loads here); show reads the source from disk.",
    );
    s
}

#[cfg(test)]
pub(crate) mod tests {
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

    /// The fixture repo (`users.py`: `UserRepo`, `UserRepo.find`,
    /// `load_user`; `main.py`: `main`) indexed into a store of its own:
    /// (the canonical root, the store).
    pub(crate) fn indexed_fixture(tag: &str) -> (PathBuf, Arc<kludge_storage::SqliteStore>) {
        let r = repo(&format!("{tag}-repo"));
        let db = Arc::new(
            kludge_storage::SqliteStore::open(tmp(&format!("{tag}-store")).join("kludge.db"))
                .unwrap(),
        );
        let ix = Index::new(
            db.clone(),
            db.clone(),
            Arc::new(kludge_kg::HashEmbedder),
            CoderIndexConfig::default(),
        );
        run_index(&ix, std::slice::from_ref(&r), false).unwrap();
        (r, db)
    }

    #[test]
    fn show_parses() {
        let cwd = canonical_root(&tmp("kg-show-parse"));
        assert_eq!(
            parse_verb(
                "show",
                &args(&["users.py#find", "--notes", "--repo", "."]),
                &cwd
            ),
            Ok(ShowCmd {
                target: "users.py#find".into(),
                repo: Some(cwd.clone()),
                notes: true,
                json: false,
            })
        );
        for bad in [&[][..], &["a", "b"], &["a", "--nope"], &["a", "--repo"]] {
            assert!(parse_verb("show", &args(bad), &cwd).is_err(), "{bad:?}");
        }
    }

    /// The plan's test: `kg show` prints exactly the symbol's indexed line
    /// range (the location on stderr), `--notes` appends a linking note's
    /// title, `--json` carries both; none is exit 1, a file shorter than
    /// the index says is a note.
    #[test]
    fn show_prints_the_indexed_lines_and_the_linking_notes() {
        use kludge_kg::code_links;
        use kludge_storage::KvStore;
        let (r, db) = indexed_fixture("kg-show");
        let env = KgEnv::over(db.clone(), db.clone());
        let sym = env.index.symbol(None, "load_user").remove(0);
        let file = std::fs::read_to_string(r.join("users.py")).unwrap();
        let want: String = file
            .lines()
            .skip(sym.start as usize - 1)
            .take((sym.end - sym.start + 1) as usize)
            .map(|l| format!("{l}\n"))
            .collect();
        assert_eq!(
            want,
            "def load_user(uid):\n    return UserRepo().find(uid)\n"
        );

        let out = run_verb(&env, &args(&["show", "load_user"]));
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert_eq!(out.stdout, want);
        let name = repo_label(&sym.repo).to_string();
        assert_eq!(
            out.notes,
            [format!(
                "{name}/users.py:{}-{}  function load_user",
                sym.start, sym.end
            )]
        );
        // The same symbol by path#name and by repo:path#name.
        for t in ["users.py#load_user", &format!("{name}:users.py#load_user")] {
            assert_eq!(run_verb(&env, &args(&["show", t])).stdout, want, "{t}");
        }
        // A method: its lines only, the class's other lines left out.
        let m = run_verb(&env, &args(&["show", "UserRepo.find"])).stdout;
        assert_eq!(
            m,
            "    def find(self, uid):\n        return self.rows[uid]\n"
        );

        // --notes with none: the source alone, a note on stderr.
        let out = run_verb(&env, &args(&["show", "load_user", "--notes"]));
        assert_eq!(out.stdout, want);
        assert!(
            out.notes.iter().any(|n| n.contains("no notes link")),
            "{:?}",
            out.notes
        );
        db.put(
            code_links::TABLE,
            &code_links::key(&name, "users.py", "load_user"),
            &code_links::encode_refs(&[code_links::LinkRef {
                id: "n1".into(),
                title: "Decision: cache users".into(),
                line: 3,
            }]),
        )
        .unwrap();
        let out = run_verb(&env, &args(&["show", "load_user", "--notes"]));
        assert_eq!(
            out.stdout,
            format!(
                "{want}\n-- notes linking {name}:users.py#load_user:\n  Decision: cache users  (line 3)\n"
            )
        );
        let out = run_verb(&env, &args(&["show", "load_user", "--notes", "--json"]));
        let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(v["source"], want.as_str());
        assert_eq!(v["start"], sym.start);
        assert_eq!(v["notes"][0]["title"], "Decision: cache users");
        assert!(out.notes.is_empty(), "{:?}", out.notes);

        let out = run_verb(&env, &args(&["show", "no_such_thing"]));
        assert_eq!(out.code(), 1);
        assert!(out.stdout.is_empty());
        assert_eq!(run_verb(&env, &args(&["show"])).code(), 2);

        // The file shrank since it was indexed: what is left, and a note.
        std::fs::write(r.join("users.py"), "x = 1\n").unwrap();
        let out = run_verb(&env, &args(&["show", "load_user"]));
        assert_eq!(out.stdout, "");
        assert!(
            out.notes
                .iter()
                .any(|n| n.contains("changed since it was indexed")),
            "{:?}",
            out.notes
        );
    }

    #[test]
    fn the_help_lists_every_verb() {
        let h = help_text();
        for (v, _) in VERBS {
            assert!(h.contains(&format!("  kludge kg {v}")), "{v} in\n{h}");
        }
        assert!(usage_of("show").starts_with("kludge kg show <name"));
    }

    #[test]
    fn search_symbol_and_show_take_their_query_on_stdin() {
        use crate::stdin_query::{DASH_NOT_ALONE, tests::Piped};
        let cwd = canonical_root(&tmp("kg-stdin"));
        let mut c = parse(&args(&["search", "-", "--k", "3"]), &cwd).unwrap();
        stdin_query(&mut c, &mut Piped::new("load user\n")).unwrap();
        assert!(matches!(&c, KgCmd::Search { query, k: 3, .. } if query == "load user"));
        let mut c = parse(&args(&["symbol", "-"]), &cwd).unwrap();
        stdin_query(&mut c, &mut Piped::new("users.py#find")).unwrap();
        assert!(matches!(&c, KgCmd::Symbol { name, .. } if name == "users.py#find"));
        assert_eq!(parse(&args(&["search", "-", "x"]), &cwd).unwrap_err(), DASH_NOT_ALONE);
        assert_eq!(parse(&args(&["symbol", "x", "-"]), &cwd).unwrap_err(), DASH_NOT_ALONE);
        let mut s = parse_verb("show", &args(&["-", "--notes"]), &cwd).unwrap();
        crate::stdin_query::resolve(&mut s.target, &mut Piped::new("load_user\n")).unwrap();
        assert_eq!(s.target, "load_user");
        assert_eq!(
            parse_verb("show", &args(&["-", "x"]), &cwd).unwrap_err().0,
            DASH_NOT_ALONE
        );
        assert_eq!(
            parse_verb("show", &args(&["a", "b"]), &cwd).unwrap_err().0,
            "unexpected `b`"
        );
        let mut tty = Piped::new("x");
        tty.tty = true;
        let mut c = parse(&args(&["search", "-"]), &cwd).unwrap();
        assert_eq!(stdin_query(&mut c, &mut tty).unwrap_err().code(), 2);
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

    /// An embedder that is down.
    struct Down;
    impl kludge_kg::Embedder for Down {
        fn embed(&self, _: &str) -> Result<Vec<f32>, String> {
            Err("embedder down".into())
        }
        fn embed_if_resident(&self, t: &str) -> Result<Vec<f32>, String> {
            self.embed(t)
        }
        fn is_resident(&self) -> bool {
            false
        }
        fn unavailable_reason(&self) -> Option<String> {
            Some("embedder down".into())
        }
    }

    /// `kg search` with the embedder down: the text matches on stdout,
    /// the `vectors unavailable` line on stderr, exit 0; nothing to
    /// match at all is the error, exit 1.
    #[test]
    fn search_with_the_embedder_down_prints_text_matches_and_says_so() {
        let r = repo("kg-down");
        let dir = tmp("kg-down-store");
        let ix = index_over(&dir, CoderIndexConfig::default());
        run_index(&ix, std::slice::from_ref(&r), false).unwrap();
        let db = Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap());
        let down = Index::new(db.clone(), db, Arc::new(Down), CoderIndexConfig::default());
        let out = search_out(&down, "load_user", None, 5, false);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert_eq!(
            out.notes,
            vec!["vectors unavailable: embedder down; text matches only".to_string()]
        );
        assert!(
            out.stdout
                .lines()
                .next()
                .unwrap()
                .ends_with("function load_user"),
            "{}",
            out.stdout
        );
        let none = search_out(&down, "zebra quokka", None, 5, false);
        assert_eq!(none.code(), 1);
        assert_eq!(none.notes, vec!["search failed: embedder down".to_string()]);
    }

    /// An embedder that works, at another dimension than the chunks'.
    struct OtherDim;
    impl kludge_kg::Embedder for OtherDim {
        fn embed(&self, _: &str) -> Result<Vec<f32>, String> {
            Ok(vec![0.5; 3])
        }
        fn embed_if_resident(&self, t: &str) -> Result<Vec<f32>, String> {
            self.embed(t)
        }
        fn is_resident(&self) -> bool {
            true
        }
        fn unavailable_reason(&self) -> Option<String> {
            None
        }
    }

    /// `kg search` / `kg neighbourhood` over chunks another model wrote
    /// at another dimension, no server to convert them: the text hits on
    /// stdout, exactly one stderr line - `kludge: vectors unavailable:
    /// <the store's reason>; text matches only` - and exit 0 (`run`
    /// exits with `Out::code`, no eyre report); the JSON rows say
    /// `"vectors": false`. Nothing on the text side: one `search failed`
    /// line, exit 1.
    #[test]
    fn a_dim_mismatch_prints_text_matches_and_one_line() {
        let r = repo("kg-dim");
        let dir = tmp("kg-dim-store");
        let ix = index_over(&dir, CoderIndexConfig::default());
        run_index(&ix, std::slice::from_ref(&r), false).unwrap();
        let db = Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap());
        let other = Index::new(
            db.clone(),
            db,
            Arc::new(OtherDim),
            CoderIndexConfig::default(),
        );
        let reason = "sqlite search: `coder/index/chunks` holds 64-dim embeddings, the query has 3";
        let line = format!("kludge: vectors unavailable: {reason}; text matches only");
        let out = search_out(&other, "load_user", None, 5, false);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert_eq!(stderr_lines(&out), vec![line.clone()]);
        assert!(
            out.stdout
                .lines()
                .next()
                .unwrap()
                .ends_with("function load_user"),
            "{}",
            out.stdout
        );
        let js = search_out(&other, "load_user", None, 5, true);
        assert!(
            js.value
                .as_array()
                .unwrap()
                .iter()
                .all(|h| h["vectors"] == false)
        );
        let n = neighbourhood_out(&other, "load_user", 0, None, None, false);
        assert_eq!(n.code(), 0, "{:?}", n.notes);
        assert_eq!(stderr_lines(&n), vec![line]);
        assert!(n.stdout.contains("load_user"), "{}", n.stdout);
        let none = search_out(&other, "zebra quokka", None, 5, false);
        assert_eq!(none.code(), 1);
        assert_eq!(
            stderr_lines(&none),
            vec![format!("kludge: search failed: {reason}")]
        );
        // A working model marks nothing.
        let ok = search_out(&ix, "load_user", None, 5, true);
        assert!(ok.notes.is_empty(), "{:?}", ok.notes);
        assert!(ok.value[0].get("vectors").is_none());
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
            "files_walked",
            "files_same_content",
            "skipped",
        ] {
            assert!(v[1].get(key).is_some(), "{key}");
        }
        for key in [
            "excluded_dirs",
            "excluded_files",
            "too_large",
            "binary",
            "secret",
            "generated",
        ] {
            assert!(v[1]["skipped"].get(key).is_some(), "skipped.{key}");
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
            vec![crate::chat::stale_index_line(1)]
        );
        // `--reset` re-cuts it.
        run_index(&sx, &[], true).unwrap();
        assert!(!sx.needs_rebuild());
    }

    #[test]
    fn hub_deps_and_links_parse() {
        let cwd = canonical_root(&tmp("kg-parse2"));
        assert_eq!(
            parse(&args(&["hub"]), &cwd).unwrap(),
            KgCmd::Hub {
                root: Some(cwd.clone()),
                json: false
            }
        );
        assert_eq!(
            parse(&args(&["hub", "--all", "--json"]), &cwd).unwrap(),
            KgCmd::Hub {
                root: None,
                json: true
            }
        );
        assert_eq!(
            parse(&args(&["deps", "--json"]), &cwd).unwrap(),
            KgCmd::Deps { json: true }
        );
        assert_eq!(
            parse(&args(&["links", "api:app/users.py#UserRepo.find"]), &cwd).unwrap(),
            KgCmd::Links {
                target: "api:app/users.py#UserRepo.find".into(),
                json: false
            }
        );
        for bad in [
            &["hub", "a", "--all"][..],
            &["hub", "--reset"],
            &["deps", "x"],
            &["links"],
            &["links", "a", "b"],
        ] {
            assert!(parse(&args(bad), &cwd).is_err(), "{bad:?}");
        }
        assert_eq!(
            parse_code_target("kludge:crates/kludge-dap/src/manager.rs#run_actor"),
            (
                Some("kludge"),
                "crates/kludge-dap/src/manager.rs",
                "run_actor"
            )
        );
        assert_eq!(
            parse_code_target("[[app/users.py#find]]"),
            (None, "app/users.py", "find")
        );
        assert_eq!(
            parse_code_target("api:README.md"),
            (Some("api"), "README.md", "")
        );
        // A dotted or spaced prefix is not a repo.
        assert_eq!(parse_code_target("a.b:c/d.rs"), (None, "a.b:c/d.rs", ""));
    }

    /// `hub` and `deps` over two fixture repos, one depending on the
    /// other's package.
    #[test]
    fn hub_and_deps_over_two_repos() {
        let web = tmp("kg-hub-web");
        std::fs::write(
            web.join("package.json"),
            r#"{"name": "web-client", "main": "index.js", "dependencies": {"axios": "^1"}}"#,
        )
        .unwrap();
        std::fs::write(web.join("index.js"), "const app = express();\n").unwrap();
        let api = tmp("kg-hub-api");
        std::fs::write(
            api.join("package.json"),
            r#"{"name": "api", "dependencies": {"web-client": "workspace:*"}}"#,
        )
        .unwrap();
        std::fs::write(api.join("server.ts"), "export function start() {}\n").unwrap();
        let (web, api) = (canonical_root(&web), canonical_root(&api));
        let ix = index_over(&tmp("kg-hub-store"), CoderIndexConfig::default());
        run_index(&ix, &[web.clone(), api.clone()], false).unwrap();

        let t = hub_out(&ix, Some(&api), false);
        assert!(!t.failed, "{:?}", t.notes);
        let name = |p: &Path| p.file_name().unwrap().to_str().unwrap().to_string();
        assert!(
            t.stdout
                .starts_with(&format!("{}  {}\n", name(&api), api.display())),
            "{}",
            t.stdout
        );
        assert!(t.stdout.contains("  package: api\n"), "{}", t.stdout);
        assert!(
            t.stdout
                .contains("  web-client workspace:*  runtime  (package.json)\n"),
            "{}",
            t.stdout
        );
        assert!(
            t.stdout.contains(&format!("depends on: {}\n", name(&web))),
            "{}",
            t.stdout
        );
        let w = hub_out(&ix, Some(&web), false).stdout;
        assert!(
            w.contains(&format!("depended on by: {}\n", name(&api))),
            "{w}"
        );
        assert!(
            w.contains("entry points:\n  index.js  const app = express();\n"),
            "{w}"
        );
        let all: serde_json::Value =
            serde_json::from_str(&hub_out(&ix, None, true).stdout).unwrap();
        assert_eq!(all.as_array().unwrap().len(), 2);
        let one: serde_json::Value =
            serde_json::from_str(&hub_out(&ix, Some(&web), true).stdout).unwrap();
        assert_eq!(one["package"], "web-client");
        assert_eq!(one["root"], web.display().to_string());
        // A root never indexed: a note and exit 1.
        let none = hub_out(&ix, Some(&canonical_root(&tmp("kg-hub-none"))), false);
        assert!(
            none.failed && none.notes[0].starts_with("no hub for "),
            "{:?}",
            none.notes
        );

        let d = deps_out(&ix, false).stdout;
        assert_eq!(
            d,
            format!(
                "{} -> {}  ({} -> {})\n",
                name(&api),
                name(&web),
                api.display(),
                web.display()
            )
        );
        let dj: serde_json::Value = serde_json::from_str(&deps_out(&ix, true).stdout).unwrap();
        assert_eq!(dj[0]["from"], api.display().to_string());
        assert_eq!(dj[0]["to_name"], name(&web));
    }

    /// `links` reads `notes/code_links` (the Notes tab's rows): by
    /// repo, path suffix and symbol; a link written without the repo
    /// matches; a file target lists every link into the file.
    #[test]
    fn links_read_the_code_link_table() {
        let dir = tmp("kg-links");
        let db = kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap();
        let put = |k: &str, v: &str| {
            kludge_storage::KvStore::put(&db, CODE_LINKS_TABLE, k.as_bytes(), v.as_bytes()).unwrap()
        };
        put(
            "api\0app/users.py\0UserRepo.find",
            r#"[{"id":"n1","title":"Decision: cache users","line":12}]"#,
        );
        put(
            "\0users.py\0UserRepo.find",
            r#"[{"id":"n2","title":"Why find is slow","line":3}]"#,
        );
        put(
            "api\0app/users.py\0",
            r#"[{"id":"n3","title":"Users module","line":1}]"#,
        );
        put(
            "web\0app/users.py\0UserRepo.find",
            r#"[{"id":"n4","title":"Other repo","line":1}]"#,
        );
        put("_gen", "7");
        let out = links_out(&db, "api:app/users.py#UserRepo.find", false);
        assert_eq!(
            out.stdout,
            "Decision: cache users  (line 12)  n1  -> [[api:app/users.py#UserRepo.find]]\n\
             Why find is slow  (line 3)  n2  -> [[users.py#UserRepo.find]]\n"
        );
        let file: serde_json::Value =
            serde_json::from_str(&links_out(&db, "api:app/users.py", true).stdout).unwrap();
        let ids: Vec<&str> = file
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap())
            .collect();
        assert_eq!(
            ids,
            ["n1", "n3", "n2"],
            "every link into the file, by title"
        );
        assert_eq!(file[0]["line"], 12);
        assert_eq!(file[0]["symbol"], "UserRepo.find");
        let none = links_out(&db, "api:other.py#x", false);
        assert!(none.stdout.is_empty());
        assert_eq!(none.notes, ["no notes link to api:other.py#x"]);
    }

    #[test]
    fn neighbourhood_and_why_parse() {
        let cwd = canonical_root(&tmp("kg-parse3"));
        assert_eq!(
            parse(
                &args(&[
                    "neighbourhood",
                    "retry",
                    "a",
                    "GET",
                    "--budget",
                    "300",
                    "--k",
                    "4"
                ]),
                &cwd
            )
            .unwrap(),
            KgCmd::Neighbourhood {
                text: "retry a GET".into(),
                budget: 300,
                k: Some(4),
                repo: None,
                json: false
            }
        );
        assert_eq!(
            parse(&args(&["neighborhood", "x", "--json"]), &cwd).unwrap(),
            KgCmd::Neighbourhood {
                text: "x".into(),
                budget: DEFAULT_BUDGET,
                k: None,
                repo: None,
                json: true
            }
        );
        assert_eq!(
            parse(
                &args(&["why", "api:app/users.py#UserRepo.find", "--json"]),
                &cwd
            )
            .unwrap(),
            KgCmd::Why {
                target: "api:app/users.py#UserRepo.find".into(),
                repo: None,
                json: true
            }
        );
        for bad in [
            &["neighbourhood"][..],
            &["neighbourhood", "x", "--budget", "lots"],
            &["search", "x", "--budget", "10"],
            &["why"],
            &["why", "a", "b"],
            &["why", "a", "--k", "2"],
        ] {
            assert!(parse(&args(bad), &cwd).is_err(), "{bad:?}");
        }
    }

    fn git(dir: &Path, a: &[&str]) -> bool {
        std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=kludge test",
                "-c",
                "user.email=test@kludge.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(a)
            .output()
            .is_ok_and(|o| o.status.success())
    }

    /// Plan section 5: `neighbourhood` packs the fixture (definitions,
    /// the hub, the chunks, the per-repo line; `--json` adds `packed`);
    /// `why` shows the linking note, the naming note, the edges both ways
    /// and the two commits `git log -S` finds; an ambiguous name lists
    /// the candidates and fails.
    #[test]
    fn neighbourhood_and_why_over_a_fixture() {
        use kludge_storage::{KvStore, VectorStore};
        let r = tmp("kg-why-repo");
        if !git(&r, &["init", "-q"]) {
            eprintln!("skipped: no git");
            return;
        }
        std::fs::write(
            r.join("users.py"),
            "class UserRepo:\n    def find(self, uid):\n        return load_user(uid)\n\n\ndef load_user(uid):\n    return {'id': uid}\n",
        )
        .unwrap();
        assert!(git(&r, &["add", "."]) && git(&r, &["commit", "-q", "-m", "users repo"]));
        std::fs::write(
            r.join("main.py"),
            "from users import load_user\n\n\ndef main():\n    print(load_user(1))\n\n\ndef find(x):\n    return x\n",
        )
        .unwrap();
        std::fs::write(r.join("other.py"), "def find(y):\n    return y\n").unwrap();
        assert!(git(&r, &["add", "."]) && git(&r, &["commit", "-q", "-m", "main calls load_user"]));
        let r = canonical_root(&r);
        let name = r.file_name().unwrap().to_str().unwrap().to_string();
        let dir = tmp("kg-why-store");
        let db = Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap());
        let ix = Index::new(
            db.clone(),
            db.clone(),
            Arc::new(kludge_kg::HashEmbedder),
            CoderIndexConfig::default(),
        );
        run_index(&ix, std::slice::from_ref(&r), false).unwrap();
        // A decision note linking `load_user`, a note naming it.
        let note = |id: &str, title: &str, body: &str, tags: &[&str]| VectorRow {
            id: id.into(),
            embedding: ix.embedder().embed(&format!("{title}\n{body}")).unwrap(),
            payload: json!({ "title": title, "body_md": body, "tags": tags, "pinned": false, "created_at": 1, "updated_at": 1 }),
        };
        use kludge_storage::VectorRow;
        VectorStore::upsert(
            db.as_ref(),
            kludge_storage::NOTES_TABLE,
            &[
                note(
                    "d1",
                    "Decision: users load by id",
                    "## Decision\nload_user takes an id, never a row.\n",
                    &["decision"],
                ),
                note("n2", "Onboarding", "Start at load_user in users.py.\n", &[]),
            ],
        )
        .unwrap();
        KvStore::put_many(
            db.as_ref(),
            kludge_kg::code_links::TABLE,
            &[
                (
                    kludge_kg::code_links::key(&name, "users.py", "load_user"),
                    kludge_kg::code_links::encode_refs(&[kludge_kg::code_links::LinkRef {
                        id: "d1".into(),
                        title: "Decision: users load by id".into(),
                        line: 2,
                    }]),
                ),
                (kludge_kg::code_links::GEN_KEY.to_vec(), b"1".to_vec()),
            ],
        )
        .unwrap();

        let n = neighbourhood_out(&ix, "who calls load_user", 2000, None, None, false);
        assert!(!n.failed, "{:?}", n.notes);
        assert!(
            n.stdout
                .starts_with("--- note: Decision: users load by id (decision, linked) ---\n"),
            "{}",
            n.stdout
        );
        assert!(n.stdout.contains("--- definitions ---\n"), "{}", n.stdout);
        assert!(n.stdout.contains("def load_user(uid)  "), "{}", n.stdout);
        assert!(
            n.stdout.contains(&format!("--- repo: {name} ---\n")),
            "{}",
            n.stdout
        );
        let last = n.stdout.lines().last().unwrap();
        assert!(
            last.starts_with(&format!("-- 0 left out, per repo: {name} "))
                && last.ends_with(" of 2000)"),
            "{last}"
        );
        let j: serde_json::Value = serde_json::from_str(
            &neighbourhood_out(&ix, "who calls load_user", 2000, None, None, true).stdout,
        )
        .unwrap();
        assert!(j["packed"]["sections"].as_array().unwrap().len() >= 3);
        assert_eq!(j["packed"]["left_out"], 0);
        // The shape `--json` has always had: no `anchor` (serde-skipped).
        for s in j["packed"]["sections"].as_array().unwrap() {
            let mut keys: Vec<&str> = s.as_object().unwrap().keys().map(String::as_str).collect();
            keys.sort();
            assert_eq!(keys, ["body", "header", "kind", "tokens"]);
        }
        assert!(
            j["hits"]
                .as_array()
                .unwrap()
                .iter()
                .any(|h| h["symbol"] == "load_user")
        );
        // A tight budget: something left out, and the line says so.
        let tight = neighbourhood_out(&ix, "who calls load_user", 60, None, None, false);
        let last = tight.stdout.lines().last().unwrap();
        assert!(!last.starts_with("-- 0 left out"), "{last}");

        let w = why_out(&ix, "load_user", None, false);
        assert!(!w.failed, "{:?}", w.notes);
        let lines: Vec<&str> = w.stdout.lines().collect();
        assert_eq!(
            lines[0],
            format!("why load_user  ({name}/users.py:6-7, function)")
        );
        assert_eq!(
            lines[1],
            format!(
                "  decisions:  Decision: users load by id  (line 2)  [[{name}:users.py#load_user]]"
            )
        );
        assert_eq!(lines[2], "  notes:      Onboarding  (mentions load_user)");
        assert!(lines[3].starts_with("  used by:    "), "{}", w.stdout);
        assert!(
            w.stdout
                .contains(&format!("{name}/users.py#UserRepo.find (1)")),
            "{}",
            w.stdout
        );
        assert!(
            w.stdout.contains(&format!("{name}/main.py#main (1)")),
            "{}",
            w.stdout
        );
        assert!(w.stdout.contains("  uses:       -\n"), "{}", w.stdout);
        let git_rows: Vec<&str> = w
            .stdout
            .lines()
            .skip_while(|l| !l.starts_with("  git:"))
            .collect();
        assert_eq!(git_rows.len(), 2, "{}", w.stdout);
        assert!(
            git_rows[0].contains("  main calls load_user  ("),
            "{}",
            w.stdout
        );
        assert!(
            git_rows[1].starts_with("              ") && git_rows[1].contains("  users repo  (")
        );
        let wj: serde_json::Value = serde_json::from_str(
            &why_out(&ix, &format!("{name}:users.py#load_user"), None, true).stdout,
        )
        .unwrap();
        assert_eq!(wj["symbol"]["qualname"], "load_user");
        assert_eq!(wj["commits"].as_array().unwrap().len(), 2);
        assert_eq!(wj["commits"][1]["subject"], "users repo");
        assert_eq!(wj["decisions"][0]["id"], "d1");
        assert_eq!(wj["notes"][0]["id"], "n2");
        // The method, the function and main.py itself (its import line).
        assert_eq!(
            wj["used_by"].as_array().unwrap().len(),
            3,
            "{}",
            wj["used_by"]
        );

        // `find` is a function in two files: the candidates, exit 1.
        let amb = why_out(&ix, "find", None, false);
        assert!(amb.failed);
        assert!(amb.notes[0].contains("names 2 symbols"), "{:?}", amb.notes);
        assert!(
            amb.stdout.contains(&format!("  {name}:other.py#find\n")),
            "{}",
            amb.stdout
        );
        assert!(
            amb.stdout.contains(&format!("  {name}:main.py#find\n")),
            "{}",
            amb.stdout
        );
        // Narrowed by the path, one.
        assert!(!why_out(&ix, "main.py#find", None, false).failed);
        let none = why_out(&ix, "nothing_here", None, false);
        assert!(none.failed && none.notes[0].contains("no symbol"));

        // `search` rows lead with the fused score they are ordered by.
        let rows = search_out(&ix, "load_user", None, 5, false).stdout;
        let first = rows.lines().next().unwrap();
        let fused: f32 = first.split_whitespace().next().unwrap().parse().unwrap();
        assert!(fused > 1.0, "the named boost: {first}");
        let _ = std::fs::remove_dir_all(&r);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
