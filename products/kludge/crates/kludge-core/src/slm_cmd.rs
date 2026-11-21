//! `kludge slm`: the in-process local model's `dataset`, `eval` and
//! `bench` (docs/plans/local-model.md, phase A).
//!
//! - `dataset` turns the user's own git history into mlx-lm chat lines
//!   built with the Git tab's exact commit prompt at the local budget
//!   (`kludge_tab_git::draft_prompt`), with the plan's skip, strip, secret
//!   and holdout rules (`dataset.rs`).
//! - `dataset --set chat` writes the chat lines a live `retrieved` turn
//!   would send (`dataset_chat.rs`, `sets.rs`).
//! - `eval` drafts each held-back (or newest) commit through every
//!   `--agent` on the tab's own path (`draft_prompt::draft_once`), shows
//!   the drafts blind as `A` / `B` / `C`, reads 1-3 ratings and writes the
//!   tally (`eval.rs`); `--set chat|tests` asks the chat's own turn,
//!   headless, over `docs/slm/{chat,tests}-eval.jsonl` (`eval_chat.rs`).
//! - `bench` (feature `bundled-llm`) measures a GGUF in this process on
//!   the plan's runtime rows (`bench.rs`).
//! - `recall` measures the help retrieval: how often the section holding
//!   an item's answer reaches the packed excerpts (`recall.rs`).
//!
//! Every verb follows the `cli_out` contract: a pure `parse_verb`, an
//! environment (`SlmEnv`: config, the slm directory, runtime, ctx), `exec`
//! -> `Out`; usage errors exit 2, failures 1.

mod bench;
#[cfg(feature = "bundled-llm")]
mod chat_bench;
mod dataset;
pub(crate) mod dataset_chat;
pub(crate) mod dataset_pr;
mod eval;
mod eval_chat;
mod eval_pr;
pub(crate) mod recall;
pub(crate) mod score;
pub(crate) mod sets;
#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod tests_v4;

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kludge_config::Config;

use crate::cli_out::{Args, Out, Usage};

pub(crate) use dataset::DatasetArgs;
pub(crate) use eval::EvalArgs;

/// Each verb's usage, the help's and the completion's source.
pub(crate) const VERBS: &[(&str, &str)] = &[
    (
        "dataset",
        "kludge slm dataset (--repo <root>... | --all) [--since <date>] [--author <email>] [--holdout 30] [--max-chars 12000] [--seed 7] [--json]\n  kludge slm dataset --set chat [--n 800] [--guides <file>] [--tools-train <file>] [--absent-train <file>] [--no-refuse-answerable | --refuse-answerable] [--gold <file>] [--emit-prompts <file>] [--seed 7] [--json]\n  kludge slm dataset --set pr (--repo <root>... | --all) [--holdout 20] [--no-releases] [--ranges 400] [--max-items 150] [--catch-releases 3] [--catch-commits 40] [--eval-ranges <file>] [--gold <file>] [--emit-prompts <file>] [--seed 7] [--json]",
    ),
    (
        "eval",
        "kludge slm eval --set commits|chat|tools|absent|tests|pr --agent <name>... [--repo <root>] [--data <dir>] [--items <file>] [--gold <file>] [--n 30] [--no-rate] [--seed 7] [--json]\n  kludge slm eval --rescore <eval.json> [--json]",
    ),
    (
        "bench",
        "kludge slm bench --model <gguf> [--set commits|chat|tests] [--commits <repo>] [--items <file>] [--n 20] [--runs 3] [--compute both|auto|metal|cpu] [--budgets 800,400,200] [--json]",
    ),
    (
        "recall",
        "kludge slm recall [--set dev|eval] [--budget 700] [--seed 7] [--json]",
    ),
];

/// The usage line of `verb` (empty for an unknown one).
pub(crate) fn usage_of(verb: &str) -> &'static str {
    VERBS
        .iter()
        .find(|(v, _)| *v == verb)
        .map(|(_, u)| *u)
        .unwrap_or("")
}

/// `kludge slm --help`.
pub(crate) fn help_text() -> String {
    let mut s = String::from(
        "kludge slm - the in-process local model's dataset, eval, bench and help recall\n\nusage:\n",
    );
    for (_, u) in VERBS {
        s.push_str("  ");
        s.push_str(u);
        s.push('\n');
    }
    s.push_str(
        "\nThe model is [router.local]'s (see docs/guides/local-model.md). Datasets go to\n\
         <slm dir>/data/<stamp>/ (0700, files 0600), evals to <slm dir>/evals/<stamp>.json;\n\
         the slm dir is $KLUDGE_SLM_DIR or ~/.kludge/slm. Nothing is sent anywhere but the\n\
         agents `eval` names.\n",
    );
    s
}

/// Hand the process's `[router.local]` to the `local` agent kind (settings
/// only: nothing loads). `Services` calls it at start, the chat pane on a
/// reload, the `slm` verbs before they draft.
pub(crate) fn configure_local(cfg: &Config) {
    kludge_agents::local::configure(kludge_agents::local::LocalSettings {
        config: cfg.router.local.clone(),
        models_dir: cfg.router.embeddings.bundled.resolved_model_dir(),
    });
}

/// `$KLUDGE_SLM_DIR`, else `slm/` in the data dir (`~/.klugutils/data/
/// kludge/slm`, before the move `~/.kludge/slm`).
pub(crate) fn slm_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("KLUDGE_SLM_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    kludge_storage::default_data_dir().join("slm")
}

/// A UTC stamp for directory and file names: `20261102T210500Z`.
pub(crate) fn utc_stamp(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Civil-from-days (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z",
        rem / 3600,
        (rem / 60) % 60,
        rem % 60
    )
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// A parsed `slm` verb.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Cmd {
    Dataset(DatasetArgs),
    Eval(EvalArgs),
    Bench(bench::BenchArgs),
    Recall(recall::RecallArgs),
}

/// `verb args...` -> the command and `--json`, or the usage error (with
/// the verb, for its help).
pub(crate) fn parse_verb(args: &[String]) -> Result<(Cmd, bool), (String, Usage)> {
    let Some(verb) = args.first() else {
        return Err((String::new(), Usage("missing a verb".into())));
    };
    let mut a = Args::new(&args[1..]);
    let json = a.flag(&["--json"]);
    let cmd = match verb.as_str() {
        "dataset" => dataset::parse(&mut a).map(Cmd::Dataset),
        "eval" => eval::parse(&mut a).map(Cmd::Eval),
        "bench" => bench::parse(&mut a).map(Cmd::Bench),
        "recall" => recall::parse(&mut a).map(Cmd::Recall),
        other => Err(Usage(format!("unknown verb `{other}`"))),
    };
    let cmd = cmd.and_then(|c| a.positionals(0, 0).map(|_| c));
    cmd.map(|c| (c, json)).map_err(|u| (verb.clone(), u))
}

/// What the verbs run against: tests build one over temp dirs.
pub(crate) struct SlmEnv {
    pub config: Arc<Config>,
    /// `<slm dir>`: `data/` and `evals/` go under it.
    pub dir: PathBuf,
    pub rt: tokio::runtime::Handle,
    pub ctx: kludge_tab_api::SessionCtx,
    /// The stamp new datasets / evals are named by.
    pub stamp: String,
    /// What the help corpus is embedded with (`[router.embeddings]`'s
    /// client; tests: the hash embedder). `None`: lexical only.
    pub embedder: Option<Arc<dyn kludge_kg::Embedder>>,
    /// `pytest` on `PATH` (the tests set's check); `None`: not run.
    pub pytest: Option<PathBuf>,
}

impl SlmEnv {
    /// The help corpus's embedder as the `slm` verbs report it:
    /// `<backend>:<model>` of `[router.embeddings]`
    /// (`ollama:nomic-embed-text`), `none` when the run is lexical only.
    pub(crate) fn embedder_label(&self, lexical: bool) -> String {
        let cfg = &self.config.router.embeddings;
        if lexical || self.embedder.is_none() {
            "none".to_string()
        } else {
            format!("{:?}:{}", cfg.backend, cfg.model).to_lowercase()
        }
    }
}

/// The interactive half of a verb: `eval` shows drafts on `display` and
/// reads ratings from `input`.
pub(crate) struct Io<'a> {
    pub input: &'a mut dyn BufRead,
    pub display: &'a mut dyn Write,
}

/// Run one parsed verb.
pub(crate) fn exec(env: &SlmEnv, cmd: Cmd, json: bool, io: &mut Io) -> Out {
    match cmd {
        Cmd::Dataset(a) => dataset::exec(env, &a, json),
        Cmd::Eval(a) => eval::exec(env, &a, json, io),
        Cmd::Bench(a) => bench::exec(env, &a, json, io),
        Cmd::Recall(a) => recall::exec(env, &a, json),
    }
}

/// `args` through the contract: a usage error before anything opens (the
/// tests' entry; `run` parses before it builds the environment).
#[cfg(test)]
pub(crate) fn run_verb(env: &SlmEnv, args: &[String], io: &mut Io) -> Out {
    match parse_verb(args) {
        Ok((cmd, json)) => exec(env, cmd, json, io),
        Err((verb, why)) => usage_error(&verb, why),
    }
}

/// `kludge slm ...` from `main`.
pub fn run(rt: tokio::runtime::Handle, args: &[String]) -> color_eyre::Result<()> {
    if args.is_empty() || matches!(args[0].as_str(), "--help" | "-h" | "help") {
        print!("{}", help_text());
        return Ok(());
    }
    let parsed = parse_verb(args);
    let (cmd, json) = match parsed {
        Ok(p) => p,
        Err((verb, why)) => return crate::cli_out::exit(usage_error(&verb, why).emit()),
    };
    let (config, warn) = crate::config_cmd::cli_config()?;
    if let Some(w) = warn {
        eprintln!("slm: config warning - {w}");
    }
    configure_local(&config);
    // The help corpus's vectors come from the configured embedder, as
    // the server's do (only the chat / tests sets use it).
    let client = Arc::new(kludge_agents::embeddings::EmbeddingClient::new_with_network(
        config.router.embeddings.clone(),
        &config.network,
    ));
    let embedder = kludge_agents::embeddings::KgEmbedder::shared(client, rt.clone());
    let env = SlmEnv {
        config: Arc::new(config),
        dir: slm_dir(),
        rt,
        ctx: kludge_tab_api::SessionCtx::from_process_env(),
        stamp: utc_stamp(now_secs()),
        embedder: Some(embedder),
        pytest: on_path("pytest"),
    };
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut display = std::io::stderr();
    let mut io = Io {
        input: &mut input,
        display: &mut display,
    };
    crate::cli_out::exit(exec(&env, cmd, json, &mut io).emit())
}

/// The usage error of `verb` (every verb's usage for an unknown one).
fn usage_error(verb: &str, why: Usage) -> Out {
    let help = if usage_of(verb).is_empty() {
        VERBS.iter().map(|(_, u)| *u).collect::<Vec<_>>().join("\n")
    } else {
        usage_of(verb).to_string()
    };
    Out::usage_error(&help, why)
}

/// `prog` on `PATH`, when it is there.
pub(crate) fn on_path(prog: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(prog))
        .find(|p| p.is_file())
}

/// A private directory (0700), made with its parents.
pub(crate) fn private_dir(p: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(p)?;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700))
}

/// Write `text` to a private file (0600).
pub(crate) fn private_file(p: &Path, text: &str) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(p)?;
    f.write_all(text.as_bytes())
}

/// `git -C <repo> <args>`'s stdout, or git's error. kludge's own helper
/// (no session child env: the CLI's environment is the user's).
pub(crate) fn git(repo: &Path, args: &[&str]) -> Result<String, String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| format!("git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {}: {}",
            args.first().copied().unwrap_or(""),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The paths a dataset never sees: secrets by name.
pub(crate) const SECRET_PATHSPECS: [&str; 5] = [
    ":(exclude,glob)**/.env*",
    ":(exclude,glob)**/*.pem",
    ":(exclude,glob)**/*.key",
    ":(exclude,glob)**/id_rsa*",
    ":(exclude,glob)**/*.p12",
];

/// Commit `c`'s change as the Git tab's commit prompt reads a staged one:
/// `git diff <c>^ <c> --stat` (trimmed) and the diff; `secrets_out`
/// leaves the secret-looking paths out of both.
pub(crate) fn commit_change(repo: &Path, c: &str, secrets_out: bool) -> Result<(String, String), String> {
    let range = format!("{c}^");
    let mut stat_args = vec!["diff", range.as_str(), c, "--stat", "--no-color"];
    let mut diff_args = vec!["diff", range.as_str(), c, "--no-color", "--no-ext-diff"];
    if secrets_out {
        for a in [&mut stat_args, &mut diff_args] {
            a.push("--");
            a.push(".");
            a.extend(SECRET_PATHSPECS);
        }
    }
    let stat = git(repo, &stat_args)?.trim().to_string();
    let diff = git(repo, &diff_args)?;
    Ok((stat, diff))
}

/// The `p`-th percentile (0-100) of `v` (nearest rank), `0` when empty.
pub(crate) fn percentile(v: &[f64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let rank = ((p / 100.0) * s.len() as f64).ceil() as usize;
    s[rank.clamp(1, s.len()) - 1]
}
