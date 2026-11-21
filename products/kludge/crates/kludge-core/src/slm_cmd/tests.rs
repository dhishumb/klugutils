//! `kludge slm` over temp git repos: fixed authors and dates, the slm dir
//! a temp dir, agents the in-process tiny fixture model. No network, no
//! python, nothing under `~/.kludge`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use kludge_tab_git::draft_prompt::COMMIT_SYSTEM_PROMPT;

use super::dataset::{self, DatasetArgs};
use super::{Io, SlmEnv, run_verb};

pub(crate) fn temp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kludge-slm-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

const ME: &str = "me@example.invalid";

/// A fixture repo whose commits get one-minute-apart dates.
pub(crate) struct Repo {
    pub dir: PathBuf,
    n: u64,
}

impl Repo {
    pub(crate) fn new(tag: &str) -> Option<Self> {
        let dir = temp(tag);
        let r = Self { dir, n: 0 };
        r.git(&["--version"], ME)?;
        r.git(&["init", "-q", "-b", "main"], ME)?;
        r.git(&["config", "user.email", ME], ME)?;
        r.git(&["config", "user.name", "me"], ME)?;
        Some(r)
    }

    pub(crate) fn git(&self, args: &[&str], email: &str) -> Option<String> {
        let date = format!("@{} +0000", 1_700_000_000 + self.n * 60);
        let out = std::process::Command::new("git")
            .args(["-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"])
            .args(args)
            .current_dir(&self.dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "a")
            .env("GIT_AUTHOR_EMAIL", email)
            .env("GIT_COMMITTER_NAME", "a")
            .env("GIT_COMMITTER_EMAIL", email)
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date)
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Write `files`, commit them as `msg` by `email`; the hash.
    pub(crate) fn commit(&mut self, files: &[(&str, &str)], msg: &str, email: &str) -> String {
        self.n += 1;
        for (p, text) in files {
            let path = self.dir.join(p);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        self.git(&["add", "-A"], email).expect("add");
        self.git(&["commit", "-q", "-m", msg], email).expect("commit");
        self.git(&["rev-parse", "HEAD"], email).unwrap().trim().to_string()
    }

    fn merge_side(&mut self, side_msg: &str, main_msg: &str) {
        self.git(&["checkout", "-q", "-b", "side"], ME).unwrap();
        self.commit(&[("side.txt", "side work, one line\n")], side_msg, ME);
        self.git(&["checkout", "-q", "main"], ME).unwrap();
        self.commit(&[("main.txt", "main work, one line\n")], main_msg, ME);
        self.n += 1;
        self.git(&["merge", "-q", "--no-ff", "side", "-m", "Merge branch 'side'"], ME)
            .expect("merge");
    }
}

fn args(holdout: usize, max_chars: usize) -> DatasetArgs {
    DatasetArgs {
        set: "commits".into(),
        n: 400,
        guides: None,
        repos: Vec::new(),
        all: false,
        since: None,
        author: None,
        holdout,
        max_chars,
        seed: 7,
        keep_miss: super::dataset_chat::KEEP_MISS,
        questions: Default::default(),
        refuse_answerable: false,
        absent_train: None,
        tools_train: None,
        gold: None,
        emit_prompts: None,
        from_releases: true,
        catch_releases: super::dataset_pr::CATCH_RELEASES,
        catch_commits: super::dataset_pr::CATCH_COMMITS,
        ranges: super::dataset_pr::RANGES_PER_REPO,
        max_items: super::dataset_pr::MAX_ITEMS_PER_REPO,
        eval_ranges: None,
    }
}

fn local() -> kludge_config::LocalLlmConfig {
    kludge_config::LocalLlmConfig::default()
}

fn read_lines(p: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(p)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn dataset_keeps_own_commits_and_skips_the_rest() {
    let Some(mut r) = Repo::new("ds-skips") else {
        return;
    };
    r.commit(&[("README.md", "the tool\n")], "initial import of the tool", ME);
    let kept1 = r.commit(&[("src/a.rs", "fn retry() {}\n")], "add the retry loop to the client", ME);
    r.commit(&[("src/b.rs", "fn other() {}\n")], "someone else's careful change", "other@example.invalid");
    r.commit(&[("src/c.rs", "fn w() {}\n")], "wip", ME);
    r.commit(&[("src/d.rs", "fn f() {}\n")], "fixup! add the retry loop to the client", ME);
    r.commit(&[("src/e.rs", "fn t() {}\n")], "tweak", ME);
    r.merge_side("side branch change, one line", "main branch change before the merge");
    let b = dataset::collect(&[r.dir.clone()], &args(0, 12_000), &local()).unwrap();
    let kept: Vec<&str> = b.examples.iter().map(|e| e.target.as_str()).collect();
    assert_eq!(kept.len(), 3, "{kept:?}");
    assert!(kept.contains(&"add the retry loop to the client"));
    assert!(kept.contains(&"side branch change, one line"));
    assert!(kept.contains(&"main branch change before the merge"));
    assert!(b.examples.iter().any(|e| e.commit == kept1));
    let s = &b.skips;
    assert_eq!(s.get("merge"), Some(&1), "{s:?}");
    assert_eq!(s.get("root commit"), Some(&1), "{s:?}");
    assert_eq!(s.get("another author"), Some(&1), "{s:?}");
    assert_eq!(s.get("wip / fixup / squash / merge subject"), Some(&2), "{s:?}");
    assert_eq!(s.get("message under 10 characters"), Some(&1), "{s:?}");
    // root, retry, other, wip, fixup, tweak, side, main, the merge.
    assert_eq!(b.seen, 9);
    // --author picks someone else's history instead.
    let mut other = args(0, 12_000);
    other.author = Some("other@example.invalid".into());
    let b = dataset::collect(&[r.dir.clone()], &other, &local()).unwrap();
    assert_eq!(b.examples.len(), 1);
    assert_eq!(b.examples[0].target, "someone else's careful change");
}

#[test]
fn dataset_strips_trailers_and_secret_paths() {
    let Some(mut r) = Repo::new("ds-strip") else {
        return;
    };
    r.commit(&[("README.md", "x\n")], "initial import of the tool", ME);
    r.commit(
        &[
            (".env", "API_TOKEN=hunter2\n"),
            ("conf/server.pem", "-----BEGIN KEY-----\n"),
            ("src/b.rs", "pub fn visible_change() {}\n"),
        ],
        "read the token from the environment\n\nThe client no longer hard-codes it.\n\nCo-Authored-By: Claude <noreply@anthropic.com>\nSigned-off-by: me <me@example.invalid>",
        ME,
    );
    let b = dataset::collect(&[r.dir.clone()], &args(0, 12_000), &local()).unwrap();
    assert_eq!(b.examples.len(), 1);
    let e = &b.examples[0];
    assert_eq!(
        e.target,
        "read the token from the environment\n\nThe client no longer hard-codes it."
    );
    assert!(!e.prompt.contains("hunter2"), "{}", e.prompt);
    assert!(!e.prompt.contains(".env"), "{}", e.prompt);
    assert!(!e.prompt.contains("server.pem"));
    assert!(e.prompt.contains("visible_change"), "{}", e.prompt);
    assert_eq!(dataset::strip_trailers("subject\n\nChange-Id: I123\n"), "subject");
}

#[test]
fn dataset_skips_oversized_prompts_without_retruncating() {
    let Some(mut r) = Repo::new("ds-big") else {
        return;
    };
    r.commit(&[("README.md", "x\n")], "initial import of the tool", ME);
    let big: String = (0..120).map(|i| format!("pub fn big_{i}() -> u32 {{ {i} }}\n")).collect();
    r.commit(&[("src/big.rs", big.as_str())], "add a hundred and twenty helpers", ME);
    r.commit(&[("src/small.rs", "pub fn s() {}\n")], "add the one small helper", ME);
    let b = dataset::collect(&[r.dir.clone()], &args(0, 1_500), &local()).unwrap();
    assert_eq!(b.skips.get("prompt over --max-chars"), Some(&1), "{:?}", b.skips);
    assert_eq!(b.examples.len(), 1);
    let e = &b.examples[0];
    assert_eq!(e.target, "add the one small helper");
    assert!(e.prompt.chars().count() <= 1_500);
    // Kept whole: the prompt is exactly the tab's at the local budget.
    let (stat, diff) = super::commit_change(&r.dir, &e.commit, true).unwrap();
    let want = kludge_tab_git::draft_prompt::commit_user_prompt(
        &stat,
        &diff,
        kludge_tab_git::draft_prompt::DiffBudget::local(local().commit_budget),
    );
    assert_eq!(e.prompt, want);
    assert!(!e.prompt.contains("diff truncated"));
}

/// Nine own commits after the root, one minute apart.
fn nine(tag: &str) -> Option<Repo> {
    let mut r = Repo::new(tag)?;
    r.commit(&[("README.md", "x\n")], "initial import of the tool", ME);
    for i in 0..9 {
        r.commit(
            &[(format!("src/m{i}.rs").as_str(), format!("pub fn m{i}() {{}}\n").as_str())],
            &format!("add module number {i} to the crate"),
            ME,
        );
    }
    Some(r)
}

#[test]
fn holdout_is_the_newest_and_disjoint_from_training() {
    let Some(r) = nine("ds-holdout") else {
        return;
    };
    let b = dataset::collect(&[r.dir.clone()], &args(3, 12_000), &local()).unwrap();
    let mut by_time = b.examples.clone();
    by_time.sort_by(|x, y| y.time.cmp(&x.time));
    let newest: Vec<String> = by_time.iter().take(3).map(|e| e.commit.clone()).collect();
    let out = temp("ds-holdout-out").join("set");
    let m = dataset::write(&out, b, &args(3, 12_000), &local()).unwrap();
    let held: Vec<String> = m["holdout"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert_eq!(held, newest);
    let eval = read_lines(&out.join("eval.jsonl"));
    let mut rest = read_lines(&out.join("train.jsonl"));
    rest.extend(read_lines(&out.join("valid.jsonl")));
    assert_eq!(eval.len(), 3);
    assert_eq!(rest.len(), 6);
    let eval_prompts: Vec<&str> = eval.iter().map(|v| v["messages"][1]["content"].as_str().unwrap()).collect();
    for v in &rest {
        assert!(v.get("commit").is_none(), "train lines carry no source");
        assert!(!eval_prompts.contains(&v["messages"][1]["content"].as_str().unwrap()));
        assert!(
            !held.iter().any(|h| v["messages"][2]["content"].as_str().unwrap().contains(h.as_str()))
        );
    }
    for (v, h) in eval.iter().zip(&held) {
        assert_eq!(v["commit"].as_str().unwrap(), h);
        assert_eq!(v["repo"].as_str().unwrap(), r.dir.display().to_string());
    }
    assert_eq!(m["train"], 5);
    assert_eq!(m["valid"], 1);
}

#[test]
fn split_is_deterministic() {
    let Some(r) = nine("ds-split") else {
        return;
    };
    let base = temp("ds-split-out");
    let mut files = Vec::new();
    for run in ["a", "b"] {
        let b = dataset::collect(&[r.dir.clone()], &args(2, 12_000), &local()).unwrap();
        let out = base.join(run);
        dataset::write(&out, b, &args(2, 12_000), &local()).unwrap();
        files.push(
            ["train.jsonl", "valid.jsonl", "eval.jsonl", "manifest.json"]
                .map(|f| std::fs::read_to_string(out.join(f)).unwrap()),
        );
    }
    assert_eq!(files[0], files[1]);
    // Another seed moves the split, not the holdout.
    let mut other = args(2, 12_000);
    other.seed = 8;
    let b = dataset::collect(&[r.dir.clone()], &other, &local()).unwrap();
    let out = base.join("c");
    dataset::write(&out, b, &other, &local()).unwrap();
    assert_eq!(std::fs::read_to_string(out.join("eval.jsonl")).unwrap(), files[0][2]);
}

#[test]
fn every_line_is_a_three_message_chat_with_the_kludge_system_prompt() {
    let Some(r) = nine("ds-lines") else {
        return;
    };
    let b = dataset::collect(&[r.dir.clone()], &args(2, 12_000), &local()).unwrap();
    let out = temp("ds-lines-out").join("set");
    dataset::write(&out, b, &args(2, 12_000), &local()).unwrap();
    for f in ["train.jsonl", "valid.jsonl", "eval.jsonl"] {
        for v in read_lines(&out.join(f)) {
            let m = v["messages"].as_array().unwrap();
            assert_eq!(m.len(), 3, "{f}");
            assert_eq!(
                m.iter().map(|x| x["role"].as_str().unwrap()).collect::<Vec<_>>(),
                ["system", "user", "assistant"]
            );
            assert_eq!(m[0]["content"].as_str().unwrap(), COMMIT_SYSTEM_PROMPT);
            assert!(m[1]["content"].as_str().unwrap().starts_with("Write a commit message"));
            assert_eq!(v.get("commit").is_some(), f == "eval.jsonl");
        }
    }
}

#[test]
fn dataset_files_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let Some(r) = nine("ds-private") else {
        return;
    };
    let rt = tokio::runtime::Runtime::new().unwrap();
    let dir = temp("ds-private-slm");
    let env = env_over(&dir, rt.handle().clone(), "");
    let mut io_in = std::io::Cursor::new(Vec::<u8>::new());
    let mut display = Vec::new();
    let mut io = Io {
        input: &mut io_in,
        display: &mut display,
    };
    let repo = r.dir.display().to_string();
    let out = run_verb(&env, &s(&["dataset", "--repo", &repo, "--holdout", "2", "--json"]), &mut io);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    let set = PathBuf::from(v["path"].as_str().unwrap());
    assert_eq!(set, dir.join("data").join("20261102T210000Z"));
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&set), 0o700);
    for f in ["train.jsonl", "valid.jsonl", "eval.jsonl", "manifest.json"] {
        assert_eq!(mode(&set.join(f)), 0o600, "{f}");
    }
}

pub(crate) fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

/// An environment over `dir` with `agents` (TOML `[[agents]]` blocks).
pub(crate) fn env_over(dir: &Path, rt: tokio::runtime::Handle, agents: &str) -> SlmEnv {
    let cfg: kludge_config::Config = toml::from_str(agents).unwrap();
    SlmEnv {
        config: Arc::new(cfg),
        dir: dir.to_path_buf(),
        rt,
        ctx: kludge_tab_api::SessionCtx::from_process_env(),
        stamp: "20261102T210000Z".into(),
        embedder: Some(Arc::new(kludge_kg::HashEmbedder)),
        pytest: None,
    }
}

#[test]
fn the_verbs_parse_and_a_usage_error_exits_2() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let dir = temp("parse");
    let env = env_over(&dir, rt.handle().clone(), "");
    let mut inp = std::io::Cursor::new(Vec::<u8>::new());
    let mut display = Vec::new();
    let mut io = Io {
        input: &mut inp,
        display: &mut display,
    };
    for bad in [
        &["dataset"][..],
        &["dataset", "--repo", "x", "--nope"],
        &["eval", "--agent", "a"],
        &["eval", "--set", "poems", "--agent", "a"],
        &["eval", "--set", "commits"],
        &["bench"],
        &["bench", "--model", "m.gguf", "--compute", "gpu"],
        &["dance"],
    ] {
        let out = run_verb(&env, &s(bad), &mut io);
        assert_eq!(out.code(), 2, "{bad:?}: {:?}", out.notes);
        assert!(out.stdout.is_empty());
    }
    let (cmd, json) = super::parse_verb(&s(&["bench", "--model", "m.gguf", "--budgets", "800,200", "--json"])).unwrap();
    assert!(json);
    let super::Cmd::Bench(b) = cmd else { panic!() };
    assert_eq!(b.budgets, [800, 200]);
    assert_eq!((b.n, b.runs, b.compute.as_str()), (20, 3, "both"));
    // An agent the config lacks is a usage error for every set.
    let out = run_verb(&env, &s(&["eval", "--set", "chat", "--agent", "a"]), &mut io);
    assert_eq!(out.code(), 2, "{:?}", out.notes);
    for bad in [&["dataset", "--set", "poems"][..], &["bench", "--model", "m.gguf", "--set", "x"]] {
        assert_eq!(run_verb(&env, &s(bad), &mut io).code(), 2, "{bad:?}");
    }
    // `--set chat` needs no repo; a chat bench parses its sets and budgets.
    let (cmd, _) = super::parse_verb(&s(&["dataset", "--set", "chat", "--n", "50"])).unwrap();
    let super::Cmd::Dataset(d) = cmd else { panic!() };
    assert_eq!((d.set.as_str(), d.n), ("chat", 50));
    assert_eq!(d.keep_miss, super::dataset_chat::KEEP_MISS);
    let (cmd, _) = super::parse_verb(&s(&["dataset", "--set", "chat", "--keep-miss", "0.25"])).unwrap();
    let super::Cmd::Dataset(d) = cmd else { panic!() };
    assert_eq!(d.keep_miss, 0.25);
    assert_eq!(d.questions, super::dataset_chat::Questions::Queries, "the default");
    let (cmd, _) = super::parse_verb(&s(&["dataset", "--set", "chat", "--questions", "all"])).unwrap();
    let super::Cmd::Dataset(d) = cmd else { panic!() };
    assert_eq!(d.questions, super::dataset_chat::Questions::All);
    let out = run_verb(&env, &s(&["dataset", "--set", "chat", "--questions", "guides"]), &mut io);
    assert_eq!(out.code(), 2, "{:?}", out.notes);
    for bad in ["1.5", "-0.1", "lots"] {
        let out = run_verb(&env, &s(&["dataset", "--set", "chat", "--keep-miss", bad]), &mut io);
        assert_eq!(out.code(), 2, "{bad}: {:?}", out.notes);
    }
    let (cmd, _) = super::parse_verb(&s(&["bench", "--model", "m.gguf", "--set", "chat"])).unwrap();
    let super::Cmd::Bench(b) = cmd else { panic!() };
    assert_eq!((b.set.as_str(), b.budgets.as_slice(), b.n_given), ("chat", &[700][..], None));
}

/// Two local agents over two tiny fixture models (different seeds, so
/// different drafts), each drafting through the tab's own path.
#[cfg(feature = "bundled-llm")]
pub(crate) fn two_local_agents(dir: &Path) -> String {
    let mut toml = String::new();
    for (name, seed) in [("alpha", 7u64), ("beta", 11)] {
        let p = dir.join(format!("{name}.gguf"));
        kludge_agents::aalpaca_lite::fixture::write_tiny_llama(
            &p,
            seed,
            Some(kludge_agents::aalpaca_lite::fixture::LLAMA3_TEMPLATE),
        )
        .unwrap();
        toml.push_str(&format!(
            "[[agents]]\nname = \"{name}\"\nkind = \"local\"\nmodel = \"{}\"\nroles = [\"commit\"]\n\n",
            p.display()
        ));
    }
    toml.push_str("[router.local]\nctx = 256\nmax_tokens = 8\nthreads = 1\ncompute = \"cpu\"\n");
    toml
}

#[cfg(feature = "bundled-llm")]
#[test]
fn eval_labels_are_blind_and_ratings_tally() {
    let Some(mut r) = Repo::new("ev-blind") else {
        return;
    };
    r.commit(&[("README.md", "x\n")], "initial import of the tool", ME);
    r.commit(&[("src/a.rs", "pub fn one() {}\n")], "add the first helper", ME);
    r.commit(&[("src/b.rs", "pub fn two() {}\n")], "add the second helper", ME);
    let dir = temp("ev-blind-slm");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let cfg = two_local_agents(&dir);
    let env = env_over(&dir, rt.handle().clone(), &cfg);
    super::configure_local(&env.config);
    // A then B for each item: 3 1, then 2 2.
    let mut inp = std::io::Cursor::new(b"3\n1\n2\n2\n".to_vec());
    let mut display = Vec::new();
    let mut io = Io {
        input: &mut inp,
        display: &mut display,
    };
    let repo = r.dir.display().to_string();
    let out = run_verb(
        &env,
        &s(&["eval", "--set", "commits", "--repo", &repo, "--n", "2", "--agent", "alpha", "--agent", "beta", "--json"]),
        &mut io,
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let shown = String::from_utf8(display).unwrap();
    assert!(!shown.contains("alpha") && !shown.contains("beta"), "{shown}");
    assert!(shown.contains("-- A --") && shown.contains("-- B --"));
    assert!(shown.contains("add the second helper"), "the reference is shown");
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    let items = v["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    // Expected per agent from each item's label map.
    let mut want: std::collections::BTreeMap<String, Vec<u8>> = Default::default();
    for (it, (ra, rb)) in items.iter().zip([(3u8, 1u8), (2, 2)]) {
        let a = it["labels"]["A"].as_str().unwrap().to_string();
        let b = it["labels"]["B"].as_str().unwrap().to_string();
        assert_ne!(a, b);
        assert_eq!(it["ratings"][&a], ra);
        assert_eq!(it["ratings"][&b], rb);
        want.entry(a).or_default().push(ra);
        want.entry(b).or_default().push(rb);
        assert!(it["drafts"]["alpha"]["latency_ms"].as_f64().is_some());
    }
    for (name, rs) in want {
        let t = &v["summary"][&name];
        let mean = rs.iter().map(|&r| r as f64).sum::<f64>() / rs.len() as f64;
        assert_eq!(t["rated"], rs.len());
        assert!((t["mean"].as_f64().unwrap() - mean).abs() < 1e-9, "{name}: {t}");
        let s3 = rs.iter().filter(|&&r| r == 3).count() as f64 / rs.len() as f64;
        let s23 = rs.iter().filter(|&&r| r >= 2).count() as f64 / rs.len() as f64;
        assert!((t["share_3"].as_f64().unwrap() - s3).abs() < 1e-9);
        assert!((t["share_2_3"].as_f64().unwrap() - s23).abs() < 1e-9);
    }
    let file = dir.join("evals/20261102T210000Z.json");
    assert!(file.exists());
    // --no-rate: drafts only.
    let mut empty = std::io::Cursor::new(Vec::<u8>::new());
    let mut display = Vec::new();
    let mut io = Io {
        input: &mut empty,
        display: &mut display,
    };
    let out = run_verb(
        &env,
        &s(&["eval", "--set", "commits", "--repo", &repo, "--n", "1", "--agent", "alpha", "--no-rate", "--json"]),
        &mut io,
    );
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(v["rated"], false);
    assert!(v["items"][0]["ratings"].as_object().unwrap().is_empty());
}

#[cfg(feature = "bundled-llm")]
#[test]
fn eval_commits_from_any_repo_takes_the_newest_n() {
    let Some(mut r) = Repo::new("ev-newest") else {
        return;
    };
    r.commit(&[("README.md", "x\n")], "initial import of the tool", ME);
    let mut hashes = Vec::new();
    for i in 0..5 {
        // Any author: the eval set is not the user's own history.
        let who = if i % 2 == 0 { ME } else { "colleague@example.invalid" };
        hashes.push(r.commit(
            &[(format!("f{i}.txt").as_str(), format!("{i}\n").as_str())],
            &format!("change number {i} of five"),
            who,
        ));
    }
    let items = super::eval::items_from_repo(&r.dir, 3).unwrap();
    let got: Vec<&str> = items.iter().map(|i| i.commit.as_str()).collect();
    let mut want: Vec<&str> = hashes.iter().rev().take(3).map(String::as_str).collect();
    assert_eq!(got, want);
    // Asking for more than there are gives every non-root commit.
    let all = super::eval::items_from_repo(&r.dir, 30).unwrap();
    want = hashes.iter().rev().map(String::as_str).collect();
    assert_eq!(all.iter().map(|i| i.commit.as_str()).collect::<Vec<_>>(), want);
    assert_eq!(all[0].reference, "change number 4 of five");
    assert_eq!(super::eval::bucket(50), "1-50");
    assert_eq!(super::eval::bucket(151), "151-300");
    assert_eq!(super::eval::bucket(301), "over 300");
}

/// `docs/slm/*.jsonl` - the chat and tests eval sets and the guide
/// training items - parse in the formats `slm eval` and `slm dataset`
/// read: kinds known, ids unique, every source resolving, every key a
/// guide answer names present in its source section.
#[test]
fn the_shipped_slm_sets_parse() {
    use super::sets;
    let chat = sets::parse_chat_eval(sets::CHAT_EVAL, "chat-eval.jsonl").unwrap();
    assert!(!chat.is_empty());
    assert!(chat.iter().any(|c| c.kind == "absent"));
    assert!(chat.iter().all(|c| c.kind == "absent" || c.source.is_some()));
    let tests = sets::parse_tests_eval(sets::TESTS_EVAL, "tests-eval.jsonl").unwrap();
    assert!(tests.iter().any(|t| t.lang == "python"));
    let guides = sets::parse_train_guides(sets::TRAIN_GUIDES, "chat-train-guides.jsonl").unwrap();
    assert!(guides.iter().any(|g| g.kind == "guide"));
    // The files on disk are the ones in the binary.
    let docs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/slm");
    for (f, text) in [
        ("chat-eval.jsonl", sets::CHAT_EVAL),
        ("tests-eval.jsonl", sets::TESTS_EVAL),
        ("chat-train-guides.jsonl", sets::TRAIN_GUIDES),
    ] {
        assert_eq!(std::fs::read_to_string(docs.join(f)).unwrap(), text, "{f}");
    }
    // No training question near-duplicates an eval one.
    for g in &guides {
        for c in &chat {
            assert!(sets::jaccard(&g.q, &c.q) < super::dataset_chat::NEAR_DUP, "{} ~ {}", g.q, c.q);
        }
    }
    // The tools set (help-other-tools), by shape only: its sources resolve
    // only where the tools are cloned, which `slm eval` checks. Written
    // separately: a tree without it skips this part.
    match std::fs::read_to_string(docs.join("tools-eval.jsonl")) {
        Ok(text) => {
            let tools = sets::parse_tools_eval_shape(&text, "tools-eval.jsonl").unwrap();
            assert!(!tools.is_empty());
            assert!(tools.iter().any(|t| t.kind != "absent"));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("docs/slm/tools-eval.jsonl not in this tree: its shape check skipped");
        }
        Err(e) => panic!("tools-eval.jsonl: {e}"),
    }
    // The held-out absent set (help design 7): parsed as `--items` reads it
    // with the three tools configured (a tool's item names no source), only
    // features that do not exist, and no question near a training guide's,
    // the question index's or another eval set's (token Jaccard < 0.8).
    let absent_text = include_str!("../../../../docs/slm/absent-eval.jsonl");
    let tools = sets::ToolsCorpus {
        names: ["plyterm", "ermine", "tatami"].map(String::from).to_vec(),
        ..Default::default()
    };
    let absent = sets::parse_chat_eval_in(absent_text, "absent-eval.jsonl", &tools).unwrap();
    assert_eq!(absent.len(), 20);
    assert_eq!(absent.iter().filter(|a| a.kind == "absent").count(), 10);
    for t in ["plyterm", "ermine", "tatami"] {
        assert!(absent.iter().filter(|a| a.kind == t).count() >= 3, "{t}");
    }
    assert!(absent.iter().all(|a| a.source.is_none()));
    // Without the tools configured, a tool's item is refused.
    assert!(sets::parse_chat_eval(absent_text, "absent-eval.jsonl").is_err());
    let near = super::dataset_chat::NEAR_DUP;
    for a in &absent {
        for g in &guides {
            assert!(sets::jaccard(&a.q, &g.q) < near, "{} ~ guide \"{}\"", a.q, g.q);
        }
        for c in &chat {
            assert!(sets::jaccard(&a.q, &c.q) < near, "{} ~ chat-eval \"{}\"", a.q, c.q);
        }
    }
    sets::parse_queries(crate::help_corpus::HELP_QUERIES, "help-queries.jsonl", &absent).unwrap();
    if let Ok(text) = std::fs::read_to_string(docs.join("tools-eval.jsonl")) {
        for t in sets::parse_tools_eval_shape(&text, "tools-eval.jsonl").unwrap() {
            for a in &absent {
                assert!(sets::jaccard(&a.q, &t.q) < near, "{} ~ tools-eval \"{}\"", a.q, t.q);
            }
        }
    }
}

/// help-other-tools design 7: a tools set's items (a tool's name as the
/// kind, `<tool>:<path>#<heading>` sources) resolve against the tools the
/// run's config reads, and are refused without them.
#[test]
fn a_tools_set_resolves_against_the_configured_tools() {
    use super::sets;
    let (dir, ply) = crate::help_corpus::tests::ply_tool("slm-tools-set");
    let set = concat!(
        r#"{"id": "p1", "kind": "ply", "q": "How do I split a pane in ply?", "a": "`ctrl+b %`.", "source": "ply:docs/USER_GUIDE.md#Panes"}"#,
        "\n",
        r#"{"id": "p2", "kind": "absent", "q": "Can ply print?", "a": "No.", "source": null}"#,
        "\n",
        r#"{"id": "k1", "kind": "kludge", "q": "Fold all hunks?", "a": "`zM`.", "source": "ref:Git tab > Git - Preview pane"}"#,
        "\n"
    );
    let tools = sets::tools_corpus(std::slice::from_ref(&ply));
    assert_eq!(tools.names, ["ply"]);
    assert_eq!(tools.status.as_deref(), Some("help docs: ply 2 files"));
    let items = sets::parse_chat_eval_in(set, "t.jsonl", &tools).unwrap();
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].kind, "ply");
    // The shape check agrees, except a kludge item is not a tools item.
    assert_eq!(
        sets::parse_tools_eval_shape(&set.lines().take(2).collect::<Vec<_>>().join("\n"), "t")
            .unwrap()
            .len(),
        2
    );
    assert!(
        sets::parse_tools_eval_shape(set, "t")
            .unwrap_err()
            .contains("t:3: `kind` is `kludge`")
    );
    let e = sets::parse_tools_eval_shape(
        r#"{"id": "x", "kind": "ply", "q": "q", "a": "a", "source": "other:README.md#X"}"#,
        "t",
    )
    .unwrap_err();
    assert!(e.contains("`source` must be `ply:<path>#<heading>`"), "{e}");
    // Without the tools configured: refused, naming the line.
    let e = sets::parse_chat_eval(set, "t.jsonl").unwrap_err();
    assert!(e.starts_with("t.jsonl:1: `kind` is `ply`"), "{e}");
    assert!(e.contains("[[chat.help_docs]]"), "{e}");
    // A heading the tool's docs lack: refused.
    let bad = set.replace("#Panes", "#Windows");
    let e = sets::parse_chat_eval_in(&bad, "t.jsonl", &tools).unwrap_err();
    assert!(e.starts_with("t.jsonl:1: "), "{e}");
    assert!(e.contains("names no section of the `ply` docs"), "{e}");
    // The CLI index holds the tool's chunks after kludge's, as a server's.
    let (ix, why) = sets::cli_index_with(None, &tools);
    assert!(why.is_some(), "no embedder: lexical");
    assert!(
        ix.chunks
            .iter()
            .any(|c| c.source == "ply:docs/USER_GUIDE.md#Panes")
    );
    assert_eq!(
        ix.chunks.len(),
        sets::cli_index(None).0.chunks.len() + tools.chunks.len()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A bad line is refused, naming its line.
#[test]
fn a_bad_set_line_is_refused_with_its_line() {
    use super::sets;
    let ok = r#"{"id": "c1", "kind": "kludge", "q": "q?", "a": "a.", "source": "ref:Git tab > Git - Preview pane"}"#;
    let cases = [
        (
            r#"{"id": "c2", "kind": "kludge", "q": "q?", "a": "a.", "source": "docs/guides/git.md#No such heading"}"#,
            "names no section",
        ),
        (r#"{"id": "c2", "kind": "kludge", "q": "q?", "a": "a.", "source": null}"#, "null only for"),
        (r#"{"id": "c2", "kind": "maybe", "q": "q?", "a": "a.", "source": null}"#, "not kludge or absent"),
        (r#"{"id": "c1", "kind": "absent", "q": "q?", "a": "a.", "source": null}"#, "id `c1` again"),
        (
            r#"{"id": "c2", "kind": "kludge", "q": "", "a": "a.", "source": "ref:Global keys > Global"}"#,
            "`q` is missing",
        ),
    ];
    for (bad, want) in cases {
        let text = format!("{ok}\n{bad}\n");
        let e = sets::parse_chat_eval(&text, "x.jsonl").unwrap_err();
        assert!(e.starts_with("x.jsonl:2: "), "{e}");
        assert!(e.contains(want), "{want}: {e}");
    }
    let e = sets::parse_tests_eval(r#"{"id": "t", "lang": "cobol", "name": "f", "code": "x"}"#, "t.jsonl")
        .unwrap_err();
    assert!(e.contains("t.jsonl:1: `lang` is `cobol`"), "{e}");
    // A guide answer naming a key its source section lacks.
    let e = sets::parse_train_guides(
        r#"{"kind": "guide", "q": "How do I rename a stash?", "a": "Press `F12` in the Stashes pane.", "source": "docs/guides/git.md#Stashes"}"#,
        "g.jsonl",
    )
    .unwrap_err();
    assert!(e.contains("g.jsonl:1: the answer names `F12`"), "{e}");
    assert!(sets::parse_train_guides(
        r#"{"kind": "guide", "q": "How do I rename a stash?", "a": "Press `r` in the Stashes pane.", "source": "docs/guides/git.md#Stashes"}"#,
        "g.jsonl",
    )
    .is_ok());
}

/// Plan test 14: `slm eval --set chat` and `--set tests` run headless -
/// two local agents on tiny fixture models (with the `help` role, so they
/// retrieve), `--no-rate`: blind labels, the file and the summary per
/// agent, `pytest` not run without one.
#[cfg(feature = "bundled-llm")]
#[test]
fn eval_chat_and_tests_run_headless() {
    let dir = temp("ev-chat-slm");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let cfg = two_local_agents(&dir).replace("roles = [\"commit\"]", "roles = [\"commit\", \"help\"]");
    let env = env_over(&dir, rt.handle().clone(), &cfg);
    super::configure_local(&env.config);
    let chat = super::sets::parse_chat_eval(super::sets::CHAT_EVAL, "c").unwrap();
    let tests = super::sets::parse_tests_eval(super::sets::TESTS_EVAL, "t").unwrap();
    for (set, n) in [("chat", chat.len()), ("tests", tests.len())] {
        let mut inp = std::io::Cursor::new(Vec::<u8>::new());
        let mut display = Vec::new();
        let mut io = Io {
            input: &mut inp,
            display: &mut display,
        };
        let out = run_verb(
            &env,
            &s(&["eval", "--set", set, "--agent", "alpha", "--agent", "beta", "--no-rate", "--json"]),
            &mut io,
        );
        assert_eq!(out.code(), 0, "{set}: {:?}", out.notes);
        let shown = String::from_utf8(display).unwrap();
        // Blind: no agent name as a word (a function may say
        // "alphanumeric").
        let named = shown
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| w == "alpha" || w == "beta");
        assert!(!named, "{set}: blind: {shown}");
        assert!(shown.contains("-- A --") && shown.contains("-- B --"), "{shown}");
        let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(v["set"], set);
        assert_eq!(v["rated"], false);
        let items = v["items"].as_array().unwrap();
        assert_eq!(items.len(), n, "{set}: every item");
        for it in items {
            let l = it["labels"].as_object().unwrap();
            assert_eq!(l.len(), 2);
            for agent in ["alpha", "beta"] {
                let d = &it["drafts"][agent];
                assert!(d["latency_ms"].as_f64().is_some(), "{d}");
                // The tiny model's window (256) cannot hold the fixed
                // prompt: each turn is the overflow notice, never cut.
                assert!(
                    d["error"].as_str().is_some_and(|e| e.contains("tokens, over the")),
                    "{set}: {d}"
                );
            }
        }
        for agent in ["alpha", "beta"] {
            assert!(v["summary"][agent]["rated"].is_number(), "{set}: {}", v["summary"]);
        }
        if set == "chat" {
            assert!(shown.contains("-- reference answer ("), "{shown}");
            assert!(items
                .iter()
                .any(|i| i["excerpts"]["chunks"].as_array().is_some_and(|c| !c.is_empty())));
            assert!(items.iter().any(|i| i["kind"] == "absent"));
        } else {
            let t = &tests[0];
            let head = format!("-- function ({}, {}) --", t.lang, t.name);
            assert!(shown.contains(&head), "{shown}");
        }
        assert!(dir.join("evals/20261102T210000Z.json").exists());
    }
    // The pytest check's file: the function, then the tests without their
    // import of it.
    let f = super::eval_chat::pytest_file(
        "def add(a, b):\n    return a + b\n",
        "Here you go:\n```python\nfrom solution import add\nimport pytest\n\ndef test_add():\n    assert add(1, 2) == 3\n```\n",
    );
    assert!(f.starts_with("def add(a, b):"), "{f}");
    assert!(!f.contains("from solution import"), "{f}");
    assert!(f.contains("import pytest") && f.contains("def test_add"), "{f}");
}

/// Plan test 17: the chat dataset holds the eval out (a near-duplicate
/// guide question is refused, naming both), refuses a guide answer
/// naming a key its source lacks, injects a source retrieval missed or
/// keeps the miss (`--keep-miss`), about one answerable item in ten.
#[test]
fn the_chat_dataset_holds_out_the_eval() {
    use super::dataset_chat::{Counts, Excerpts, KEEP_MISS, NOT_COVERED, Questions, build, dataset_index, messages};
    use super::sets;
    let emb: Arc<dyn kludge_kg::Embedder> = Arc::new(kludge_kg::HashEmbedder);
    let eval = sets::parse_chat_eval(sets::CHAT_EVAL, "chat-eval.jsonl").unwrap();
    // A near-duplicate of the first sourced eval question: the same
    // words, a question mark added.
    let held = eval.iter().find(|c| c.source.is_some()).unwrap();
    let line = serde_json::json!({
        "kind": "guide",
        "q": format!("{}?", held.q),
        "a": held.a,
        "source": held.source,
    })
    .to_string();
    let dup = sets::parse_train_guides(&line, "g.jsonl").unwrap();
    let e = build(Some(&emb), &dup, "g.jsonl", &eval, 10, 7, 700, KEEP_MISS, Questions::Queries).unwrap_err();
    assert!(e.contains("g.jsonl:1"), "{e}");
    assert!(e.contains(&held.id) && e.contains(&held.q), "{e}");
    // A missing key, through the verb: exit 1, the line named.
    let dir = temp("ds-chat-bad");
    std::fs::write(
        dir.join("g.jsonl"),
        r#"{"kind": "guide", "q": "How do I rename a stash?", "a": "Press `F12`.", "source": "docs/guides/git.md#Stashes"}"#,
    )
    .unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let env = env_over(&dir, rt.handle().clone(), "");
    let mut inp = std::io::Cursor::new(Vec::<u8>::new());
    let mut display = Vec::new();
    let mut io = Io {
        input: &mut inp,
        display: &mut display,
    };
    let guides = dir.join("g.jsonl").display().to_string();
    let out = run_verb(&env, &s(&["dataset", "--set", "chat", "--guides", &guides]), &mut io);
    assert_eq!(out.code(), 1);
    assert!(out.notes[0].contains("the answer names `F12`"), "{:?}", out.notes);

    // A source retrieval misses: injected with `--keep-miss 0`, kept a
    // miss (the real excerpts, "not covered") with 1 - the terminal
    // section for a question about bookmarks.
    let odd = sets::parse_train_guides(
        r#"{"kind": "guide", "q": "Where do my directory bookmarks live?", "a": "Hiding the terminal keeps the shell running until you leave it.", "source": "docs/guides/terminal.md#Toggle / resize"}"#,
        "g.jsonl",
    )
    .unwrap();
    let b = build(Some(&emb), &odd, "g.jsonl", &eval, 1, 7, 700, 0.0, Questions::Queries).unwrap();
    let ex = &b.examples[0];
    assert_eq!(ex.state, Excerpts::Injected, "the source was not retrieved");
    assert_eq!(b.misses, 1);
    assert!(
        ex.user.contains("--- Inline terminal > Toggle / resize (docs/guides/terminal.md) ---"),
        "{}",
        ex.user
    );
    let kept = build(Some(&emb), &odd, "g.jsonl", &eval, 1, 7, 700, 1.0, Questions::Queries).unwrap();
    let k = &kept.examples[0];
    assert_eq!(k.state, Excerpts::KeptMissing);
    assert_eq!(k.answer, NOT_COVERED);
    assert!(!k.user.contains("(docs/guides/terminal.md) ---"), "{}", k.user);
    let (ix, _) = dataset_index(Some(&emb), Questions::Queries);
    let (_, plain, _) = messages(&ix, Some(&emb), &odd[0].q, 700, &Default::default());
    assert_eq!(k.user, plain, "a kept miss carries the live turn's excerpts");

    // The shipped set at 400: keys fill it up; about one answerable item
    // in ten keeps its miss and answers so; the system prompt is the live
    // one.
    let guides = sets::parse_train_guides(sets::TRAIN_GUIDES, "g").unwrap();
    let b = build(Some(&emb), &guides, "g", &eval, 400, 7, 700, KEEP_MISS, Questions::Queries).unwrap();
    assert_eq!(b.examples.len(), 400);
    for e in &b.examples {
        assert_eq!(e.system, crate::help_corpus::compact_system_prompt());
        assert!(e.user.ends_with(&e.q), "the question last");
        if matches!(e.state, Excerpts::KeptMissing | Excerpts::LeftOut) {
            assert_eq!(e.answer, NOT_COVERED);
        } else if e.answerable() {
            assert_ne!(e.answer, NOT_COVERED);
        }
        for c in &eval {
            assert!(sets::jaccard(&e.q, &c.q) < super::dataset_chat::NEAR_DUP, "{}", e.q);
        }
    }
    let c = Counts::of(&b);
    assert_eq!(c.injected + c.kept_missing, b.misses);
    assert_eq!(
        c.kept_missing,
        ((KEEP_MISS * c.answerable as f64).round() as usize).min(b.misses)
    );
    assert!(b.examples.iter().any(|e| e.kind == "keys" && e.answer.contains(", press `")));
    let absent = guides.iter().filter(|g| g.kind == "absent").count();
    assert_eq!(b.examples.iter().filter(|e| e.kind == "absent").count(), absent);
    assert!(b.lexical_only.is_none());
    // The live tunables, the training questions left out of the index.
    assert_eq!((b.params.clone(), b.questions), (Questions::Queries.params(), Questions::Queries));
    assert_eq!(b.corpus_sha, ix.sha);
    // Deterministic.
    let again = build(Some(&emb), &guides, "g", &eval, 400, 7, 700, KEEP_MISS, Questions::Queries).unwrap();
    assert_eq!(
        b.examples.iter().map(|e| (&e.q, &e.user, &e.answer, e.state)).collect::<Vec<_>>(),
        again.examples.iter().map(|e| (&e.q, &e.user, &e.answer, e.state)).collect::<Vec<_>>()
    );
}

/// A fixture with a known miss count: ten questions that share nothing
/// with their source (misses, counted here through the live turn's own
/// excerpts) among thirty shipped guide lines.
fn miss_fixture(
    emb: &Arc<dyn kludge_kg::Embedder>,
) -> (Vec<super::sets::GuideItem>, usize, usize) {
    use super::sets;
    let odd = [
        "Where do my directory bookmarks live?",
        "Which colour is the commit graph drawn in?",
        "Can the response pane wrap long JSON lines?",
        "How many notes fit on one page of the list?",
        "Does the vault viewer keep a token on disk?",
        "What does the status row show for a profile?",
        "How is a DynamoDB table scanned page by page?",
        "Where do the image previews of the files tab come from?",
        "What happens to a breakpoint when the file changes?",
        "Which agent drafts the pull request comment?",
    ];
    let mut text = String::new();
    for q in odd {
        text.push_str(&serde_json::json!({
            "kind": "guide",
            "q": q,
            "a": "Hiding the terminal keeps the shell running until you leave it.",
            "source": "docs/guides/terminal.md#Toggle / resize",
        }).to_string());
        text.push('\n');
    }
    for l in sets::TRAIN_GUIDES.lines().filter(|l| l.contains("\"guide\"")).take(30) {
        text.push_str(l);
        text.push('\n');
    }
    for l in sets::TRAIN_GUIDES.lines().filter(|l| l.contains("\"absent\"")).take(8) {
        text.push_str(l);
        text.push('\n');
    }
    let guides = sets::parse_train_guides(&text, "fixture.jsonl").unwrap();
    let (ix, _) = super::dataset_chat::dataset_index(Some(emb), super::dataset_chat::Questions::Queries);
    let mut misses = 0;
    let mut answerable = 0;
    for g in guides.iter().filter(|g| g.kind == "guide") {
        answerable += 1;
        let src = crate::help_corpus::resolve_source(&ix.chunks, g.source.as_deref().unwrap()).unwrap();
        let got = sets::excerpts(&ix, Some(emb), &g.q, false, 700, &Default::default())
            .map(|p| p.chunks)
            .unwrap_or_default();
        let section = src.iter().any(|&i| ix.chunks[i].in_system) || src.iter().any(|s| got.contains(s));
        let keys = super::recall::keys_reach(&ix, &got, &g.a, &super::recall::loose_system());
        if super::dataset_chat::answer_missed(section, keys) {
            misses += 1;
        }
    }
    (guides, answerable, misses)
}

/// Design 6: `--keep-miss` over a fixture with a known miss count - 0
/// injects every miss (6.3's rule), 1 keeps every one with the "not
/// covered" answer, the default keeps a tenth of the answerable items,
/// the same ones on every run of a seed; absent items never change.
#[test]
fn keep_miss_keeps_a_share_of_the_misses_and_leaves_absent_items_alone() {
    use super::dataset_chat::{Counts, Excerpts, KEEP_MISS, NOT_COVERED, Questions, build, dataset_index, messages};
    let emb: Arc<dyn kludge_kg::Embedder> = Arc::new(kludge_kg::HashEmbedder);
    let (guides, answerable, misses) = miss_fixture(&emb);
    assert_eq!(answerable, 40);
    assert!(misses >= 8, "the odd questions miss: {misses}");
    let n = guides.len();
    let run = |keep: f64| build(Some(&emb), &guides, "f", &[], n, 7, 700, keep, Questions::Queries).unwrap();
    let (ix, _) = dataset_index(Some(&emb), Questions::Queries);
    let plain = |q: &str| messages(&ix, Some(&emb), q, 700, &Default::default()).1;

    // 0: every miss injected, the answers the items' own.
    let none = run(0.0);
    let c0 = Counts::of(&none);
    assert_eq!((none.misses, c0.injected, c0.kept_missing), (misses, misses, 0));
    assert_eq!(c0.answerable, answerable);
    assert_eq!(c0.retrieved, answerable - misses);
    for (e, g) in none.examples.iter().zip(&guides) {
        if !e.answerable() {
            continue;
        }
        assert_eq!(e.answer, g.a, "{}", e.q);
        match e.state {
            Excerpts::Injected => assert_ne!(e.user, plain(&e.q), "{}", e.q),
            Excerpts::Retrieved | Excerpts::InPrompt | Excerpts::KeysElsewhere => assert_eq!(e.user, plain(&e.q)),
            s => panic!("{s:?} with --keep-miss 0: {}", e.q),
        }
    }

    // 1: every miss kept - the live excerpts, "not covered".
    let all = run(1.0);
    let c1 = Counts::of(&all);
    assert_eq!((c1.injected, c1.kept_missing), (0, misses));
    for (a, z) in all.examples.iter().zip(&none.examples) {
        if !a.answerable() {
            continue;
        }
        if z.state == Excerpts::Injected {
            assert_eq!(a.state, Excerpts::KeptMissing, "{}", a.q);
            assert_eq!(a.answer, NOT_COVERED);
            assert_eq!(a.user, plain(&a.q), "{}", a.q);
        } else {
            assert_eq!((a.state, &a.user, &a.answer), (z.state, &z.user, &z.answer));
        }
    }

    // The default: a tenth of the 40 answerable items keep their miss.
    let d = run(KEEP_MISS);
    let cd = Counts::of(&d);
    assert_eq!(cd.kept_missing, 4, "round(0.10 x 40), there being {misses} misses");
    assert_eq!(cd.injected, misses - 4);
    assert_eq!(cd.retrieved, c0.retrieved);
    let again = run(KEEP_MISS);
    assert_eq!(Counts::of(&again), cd);
    let kept = |b: &super::dataset_chat::Built| {
        b.examples
            .iter()
            .filter(|e| e.state == Excerpts::KeptMissing)
            .map(|e| e.q.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(kept(&d), kept(&again), "the same items on every run");
    // Another seed may pick other misses, never another count.
    let other = build(Some(&emb), &guides, "f", &[], n, 8, 700, KEEP_MISS, Questions::Queries).unwrap();
    assert_eq!(Counts::of(&other).kept_missing, 4);
    // Every kept item was a miss: kept + injected cover exactly 0's
    // injected ones.
    for (x, z) in d.examples.iter().zip(&none.examples) {
        assert_eq!(
            matches!(x.state, Excerpts::Injected | Excerpts::KeptMissing),
            z.state == Excerpts::Injected,
            "{}",
            x.q
        );
    }

    // Absent items: the same lines whatever --keep-miss says.
    let absent = |b: &super::dataset_chat::Built| {
        b.examples
            .iter()
            .filter(|e| !e.answerable())
            .map(|e| (e.q.clone(), e.user.clone(), e.answer.clone(), e.state))
            .collect::<Vec<_>>()
    };
    assert_eq!(absent(&none).len(), 8);
    assert_eq!(absent(&none), absent(&all));
    assert_eq!(absent(&none), absent(&d));
    for (e, g) in d.examples.iter().zip(&guides).filter(|(e, _)| !e.answerable()) {
        match e.state {
            Excerpts::LeftOut => assert_eq!(e.answer, NOT_COVERED),
            _ => assert_eq!(e.answer, g.a),
        }
    }
}

/// Design 6 (c): by default the dataset retrieves from an index that
/// holds `help-queries.jsonl`'s questions but none of the training
/// items' own (the train guides' questions; key questions never were),
/// as `slm recall --questions queries` measures dev; `--questions all`
/// is the live index and builds what the run before this change built.
#[test]
fn the_dataset_index_leaves_the_training_questions_out() {
    use super::dataset_chat::{Excerpts, KEEP_MISS, Questions, build, dataset_index, messages};
    use super::sets;
    use std::collections::HashSet;
    let emb: Arc<dyn kludge_kg::Embedder> = Arc::new(kludge_kg::HashEmbedder);
    let attached = |ix: &crate::help_corpus::HelpIndex| -> HashSet<String> {
        ix.chunks.iter().flat_map(|c| c.questions.iter().cloned()).collect()
    };
    let query_qs: HashSet<String> = crate::help_corpus::question_lines(true, false)
        .into_iter()
        .map(|(_, q)| q)
        .collect();
    let guides = sets::parse_train_guides(sets::TRAIN_GUIDES, "g").unwrap();
    let own: Vec<&str> = guides
        .iter()
        .filter(|g| g.kind == "guide" && !query_qs.contains(&g.q))
        .map(|g| g.q.as_str())
        .collect();
    assert!(own.len() > 50, "{} training questions", own.len());

    let (honest, why) = dataset_index(Some(&emb), Questions::Queries);
    assert!(why.is_none());
    let qs = attached(&honest);
    for q in &own {
        assert!(!qs.contains(*q), "a training question is in the dataset's index: {q}");
    }
    assert!(!query_qs.is_empty() && query_qs.iter().all(|q| qs.contains(q)), "help-queries stays in");
    assert!(!honest.params.guide_questions && honest.params.queries);

    // `all` is the live index (the CLI's `cli_index`), which holds them.
    let (all, _) = dataset_index(Some(&emb), Questions::All);
    let (live, _) = sets::cli_index(Some(&emb));
    assert_eq!(all.sha, live.sha);
    assert_ne!(honest.sha, live.sha);
    let live_qs = attached(&live);
    assert!(own.iter().all(|q| live_qs.contains(*q)));

    // `--questions all` builds the old lines: every retrieved or kept
    // line carries the live index's excerpts.
    let b = build(Some(&emb), &guides, "g", &[], 200, 7, 700, KEEP_MISS, Questions::All).unwrap();
    assert_eq!(b.params, crate::help_corpus::RetrievalParams::default());
    for e in b.examples.iter().filter(|e| e.answerable()) {
        if matches!(e.state, Excerpts::Retrieved | Excerpts::InPrompt | Excerpts::KeysElsewhere | Excerpts::KeptMissing) {
            let (_, user, _) = messages(&live, Some(&emb), &e.q, 700, &Default::default());
            assert_eq!(e.user, user, "{}", e.q);
        }
    }
    // ... and the honest default misses more of the training items.
    let d = build(Some(&emb), &guides, "g", &[], 200, 7, 700, KEEP_MISS, Questions::Queries).unwrap();
    assert!(d.misses > b.misses, "honest {} vs live {}", d.misses, b.misses);
}

/// The miss test is the answer's, not the section's: an answer naming
/// keys misses only when one of them is not in the excerpts (or the fixed
/// prompt) as a whole key; one naming none falls back to the section.
/// Fixture: a question whose packed excerpts leave its source section out
/// but carry the answer's key from a neighbour - not a miss, its own
/// answer over the real excerpts, no injection; the same question with a
/// keyless answer is a section miss and is acted on.
#[test]
fn a_key_carried_by_a_neighbour_is_not_a_miss() {
    use super::dataset_chat::{Counts, Excerpts, NOT_COVERED, Questions, answer_missed, build, dataset_index, messages};
    use super::recall::{has_key, keys_reach, loose_system};
    use super::sets;
    // The rule.
    assert!(!answer_missed(false, Some(true)), "every key there, section absent: not a miss");
    assert!(answer_missed(true, Some(false)), "a key missing, section there: a miss");
    assert!(answer_missed(false, None) && !answer_missed(true, None), "no keys: the section");

    let emb: Arc<dyn kludge_kg::Embedder> = Arc::new(kludge_kg::HashEmbedder);
    let (ix, _) = dataset_index(Some(&emb), Questions::Queries);
    let q = "Where do my directory bookmarks live?";
    let (_, plain, got) = messages(&ix, Some(&emb), q, 700, &Default::default());
    let got = got.unwrap();
    let packed_text = sets::loose(&sets::section_text(&ix.chunks, &got));
    let packed_sources: std::collections::HashSet<&str> =
        got.iter().map(|&i| ix.chunks[i].source.as_str()).collect();
    // A key the excerpts carry that a section they leave out names too.
    let (key, source) = sets::backticks(&packed_text)
        .into_iter()
        .filter(|k| k.len() > 1 && has_key(&packed_text, &sets::loose(k)))
        .find_map(|k| {
            let lk = sets::loose(&k);
            ix.chunks
                .iter()
                .filter(|c| !c.in_system && c.guide.is_some() && !packed_sources.contains(c.source.as_str()))
                .find(|c| {
                    let idx = crate::help_corpus::resolve_source(&ix.chunks, &c.source).unwrap_or_default();
                    !idx.iter().any(|i| got.contains(i))
                        && has_key(&sets::loose(&sets::section_text(&ix.chunks, &idx)), &lk)
                })
                .map(|c| (k.clone(), c.source.clone()))
        })
        .expect("a key both in the excerpts and in a section they leave out");
    let line = |a: &str| {
        serde_json::json!({"kind": "guide", "q": q, "a": a, "source": source}).to_string()
    };
    let keyed_answer = format!("Press `{key}`.");
    let keyed = sets::parse_train_guides(&line(&keyed_answer), "g.jsonl").unwrap();
    assert_eq!(
        keys_reach(&ix, &got, &keyed_answer, &loose_system()),
        Some(true),
        "`{key}` reaches the model"
    );
    for keep in [0.0, 1.0] {
        let b = build(Some(&emb), &keyed, "g.jsonl", &[], 1, 7, 700, keep, Questions::Queries).unwrap();
        let e = &b.examples[0];
        assert_eq!(e.state, Excerpts::KeysElsewhere, "{source} for `{key}`, keep-miss {keep}");
        assert_eq!(e.answer, keyed_answer, "its real answer");
        assert_eq!(e.user, plain, "the real excerpts, nothing injected");
        assert_eq!((b.misses, b.section_misses), (0, 1));
        let c = Counts::of(&b);
        assert_eq!((c.retrieved, c.keys_elsewhere, c.injected, c.kept_missing), (1, 1, 0, 0));
    }
    // The same question, the answer naming no key: the section decides.
    let prose = sets::parse_train_guides(&line("The guide explains it."), "g.jsonl").unwrap();
    let b = build(Some(&emb), &prose, "g.jsonl", &[], 1, 7, 700, 1.0, Questions::Queries).unwrap();
    assert_eq!((b.misses, b.section_misses), (1, 1));
    assert_eq!(b.examples[0].state, Excerpts::KeptMissing);
    assert_eq!(b.examples[0].answer, NOT_COVERED);
    let b = build(Some(&emb), &prose, "g.jsonl", &[], 1, 7, 700, 0.0, Questions::Queries).unwrap();
    assert_eq!(b.examples[0].state, Excerpts::Injected);
}

/// A binding whose description holds backticks (the editor's text
/// objects: "Inside / around: `w` `W` ... - `diw` `ci\"` `da(`, and in
/// visual mode") gives no key item - its prose would come back as keys
/// (`, and in visual mode.`) - and every key item names its own key
/// alone, in the question and the answer.
#[test]
fn a_binding_with_backticks_in_its_description_gives_no_key_item() {
    let (ix, _) = super::sets::cli_index(None);
    let line = ix
        .chunks
        .iter()
        .flat_map(|c| c.text.lines())
        .find(|l| l.contains("Inside / around:"))
        .expect("the text-object binding is in the corpus");
    let (key, desc) = crate::help_corpus::binding(line).unwrap();
    assert!(desc.contains('`'), "{desc}");
    // Every key a binding of the corpus has (`; / ,` is one: a comma in a
    // key is fine, a comma of prose is not).
    let binding_keys: std::collections::HashSet<&str> = ix
        .chunks
        .iter()
        .flat_map(|c| c.text.lines())
        .filter_map(|l| crate::help_corpus::binding(l).map(|(k, _)| k))
        .collect();
    let items = super::dataset_chat::key_items(&ix, 7);
    assert!(items.len() > 100, "{} key items", items.len());
    for it in &items {
        assert!(!it.q.contains("Inside / around") && !it.q.contains("inside / around"), "{}", it.q);
        assert!(!it.q.contains(&format!("`{key}`")), "{}", it.q);
        // "In <place>, press `<key>`: <description>." - the place (a section
        // title) may hold backticks of its own; the rest only the key.
        let (head, rest) = it.a.split_once(", press ").expect(&it.a);
        let place = head.strip_prefix("In ").unwrap_or(head);
        let keys = super::sets::backticks(rest);
        assert_eq!(keys.len(), 1, "one key in {:?}", it.a);
        assert!(binding_keys.contains(keys[0].as_str()), "{:?} is no binding's key", keys[0]);
        assert!(!keys[0].contains(", and"), "{:?}", keys[0]);
        let q_rest = it.q.replacen(place, "", 1);
        let in_q = super::sets::backticks(&q_rest);
        assert!(in_q.is_empty() || in_q == keys, "{} / {}", it.q, it.a);
    }
}

/// `slm dataset --set chat` writes `<stamp>-chat/` (0700) with 90 / 10
/// train / valid lines (0600), each a three-message chat, and a manifest.
#[test]
fn the_chat_dataset_files_are_private_and_split() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp("ds-chat-files");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let env = env_over(&dir, rt.handle().clone(), "");
    let mut inp = std::io::Cursor::new(Vec::<u8>::new());
    let mut display = Vec::new();
    let mut io = Io {
        input: &mut inp,
        display: &mut display,
    };
    let out = run_verb(&env, &s(&["dataset", "--set", "chat", "--n", "300", "--json"]), &mut io);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert!(
        !out.notes.iter().any(|n| n.contains("leaves no room")),
        "{:?}",
        out.notes
    );
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    let set = PathBuf::from(v["path"].as_str().unwrap());
    assert_eq!(set, dir.join("data").join("20261102T210000Z-chat"));
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&set), 0o700);
    let train = read_lines(&set.join("train.jsonl"));
    let valid = read_lines(&set.join("valid.jsonl"));
    // 300 items (the guide lines, then keys) less those the automatic
    // check drops, about one in ten held for validation by the seeded hash.
    let dropped = v["dropped_by_score"].as_array().unwrap().len();
    assert!(dropped < 30, "{dropped} dropped");
    assert_eq!(train.len() + valid.len() + dropped, 300);
    assert!((15..=45).contains(&valid.len()), "{} valid", valid.len());
    for f in ["train.jsonl", "valid.jsonl", "manifest.json"] {
        assert_eq!(mode(&set.join(f)), 0o600, "{f}");
    }
    for l in train.iter().chain(&valid) {
        let roles: Vec<&str> = l["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["role"].as_str().unwrap())
            .collect();
        assert_eq!(roles, ["system", "user", "assistant"]);
    }
    let shipped =
        super::sets::parse_train_guides(super::sets::TRAIN_GUIDES, "g").unwrap();
    let shipped_absent = shipped.iter().filter(|g| g.kind == "absent").count();
    assert_eq!(v["items"], (300 - dropped) as u64);
    let absent = v["absent"].as_u64().unwrap() as usize;
    assert!(absent <= shipped_absent && absent + 10 >= shipped_absent, "{absent}");
    assert!(v["guides"].as_u64().unwrap() as usize <= shipped.len() - shipped_absent);
    assert_eq!(
        v["keys"].as_u64().unwrap() + v["guides"].as_u64().unwrap() + absent as u64,
        (300 - dropped) as u64
    );
    // No answerable line refuses (--no-refuse-answerable, the default).
    assert_eq!(v["refusal_targets"], 0, "{}", v["refusal_targets"]);
    assert_eq!(v["kept_missing"], 0);
    assert_eq!(v["refuse_answerable"], false);
    // The counts design 6 asks for: answerable retrieved / injected / kept
    // missing, absent, the embedder - in the manifest, the JSON and the
    // summary line that leads the text.
    let manifest: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(set.join("manifest.json")).unwrap()).unwrap();
    let (r, i, k) = (
        v["retrieved"].as_u64().unwrap(),
        v["injected"].as_u64().unwrap(),
        v["kept_missing"].as_u64().unwrap(),
    );
    let answerable = (300 - dropped - absent) as u64;
    assert_eq!(v["answerable"], answerable);
    assert_eq!(r + i + k, answerable);
    // The misses are counted before the check drops a line.
    assert!(i + k <= v["answer_misses"].as_u64().unwrap());
    let section_misses = v["section_misses"].as_u64().unwrap();
    // Every answer miss but a keyed one whose section was packed is a
    // section miss too; a section miss whose keys all came is not one.
    assert!(v["keys_elsewhere"].as_u64().unwrap() <= section_misses);
    assert_eq!(v["keep_miss"], 0.0);
    assert_eq!(v["embedder"], "ollama:nomic-embed-text");
    assert_eq!(v["retrieval"]["questions"], "queries");
    assert_eq!(v["retrieval"]["live_tunables"], true);
    assert_eq!(v["retrieval"]["live_index"], false);
    let summary = format!(
        "answerable {answerable} (retrieved {r}, injected {i}, kept missing {k}; {} answer misses ({section_misses} section \
         misses), keep-miss 0); absent {absent}; embedder \
         ollama:nomic-embed-text",
        v["answer_misses"]
    );
    assert_eq!(v["summary"], summary.as_str());
    for key in [
        "summary",
        "answerable",
        "retrieved",
        "injected",
        "kept_missing",
        "keys_elsewhere",
        "answer_misses",
        "section_misses",
        "absent",
        "embedder",
    ] {
        assert_eq!(manifest[key], v[key], "{key}");
    }
    let mut inp = std::io::Cursor::new(Vec::<u8>::new());
    let mut display = Vec::new();
    let mut io = Io {
        input: &mut inp,
        display: &mut display,
    };
    let text = run_verb(&env, &s(&["dataset", "--set", "chat", "--n", "300"]), &mut io);
    assert_eq!(text.code(), 0, "{:?}", text.notes);
    assert_eq!(text.stdout.lines().next(), Some(summary.as_str()), "{}", text.stdout);
    assert!(text.stdout.contains("answerable: retrieved / injected / kept missing"));
    assert!(
        text.stdout
            .lines()
            .any(|l| l.starts_with("embedder ") && l.ends_with(" ollama:nomic-embed-text")),
        "{}",
        text.stdout
    );
}

/// `--n` counts every item, the file items first: an `--n` at or under
/// their count leaves no key item, says so on stderr and writes `keys: 0`
/// in the manifest; the chat set's default `--n` is 800, the others' 400.
#[test]
fn an_n_under_the_file_items_warns_and_writes_no_keys() {
    assert_eq!(
        super::dataset_chat::NO_ROOM_FOR_KEYS,
        "slm dataset: --n {n} leaves no room for key items (the files hold {files}); raise --n"
    );
    let (cmd, _) = super::parse_verb(&s(&["dataset", "--set", "chat"])).unwrap();
    let super::Cmd::Dataset(d) = cmd else {
        panic!()
    };
    assert_eq!(d.n, 800);
    let (cmd, _) = super::parse_verb(&s(&["dataset", "--all"])).unwrap();
    let super::Cmd::Dataset(d) = cmd else {
        panic!()
    };
    assert_eq!(d.n, 400, "the commits set keeps its default");
    let dir = temp("ds-chat-no-room");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let env = env_over(&dir, rt.handle().clone(), "");
    let mut inp = std::io::Cursor::new(Vec::<u8>::new());
    let mut display = Vec::new();
    let mut io = Io {
        input: &mut inp,
        display: &mut display,
    };
    let out = run_verb(
        &env,
        &s(&["dataset", "--set", "chat", "--n", "100", "--json"]),
        &mut io,
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(v["keys"], 0);
    assert_eq!(v["n"], 100);
    let dropped = v["dropped_by_score"].as_array().unwrap().len() as u64;
    let files = v["guides"].as_u64().unwrap() + v["absent"].as_u64().unwrap() + dropped;
    assert!(files > 100, "{files} file items");
    let line = super::dataset_chat::no_room_line(100, files as usize);
    assert_eq!(
        line,
        format!(
            "slm dataset: --n 100 leaves no room for key items (the files hold {files}); raise --n"
        )
    );
    assert_eq!(
        out.notes.iter().filter(|n| **n == line).count(),
        1,
        "{:?}",
        out.notes
    );
    let manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(PathBuf::from(v["path"].as_str().unwrap()).join("manifest.json"))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["keys"], 0);
}

/// MEASUREMENT (ignored): the local chat and tests turns on a real GGUF,
/// as `kludge slm bench --set chat | tests` prints them - here with the
/// hash embedder (retrieval timed without a model load). The model:
/// `KLUDGE_SLM_MODEL`; `KLUDGE_SLM_BUDGETS` (default `400,700,1000`),
/// `KLUDGE_SLM_RUNS` (3), `KLUDGE_SLM_COMPUTE` (`auto`).
/// `KLUDGE_SLM_MODEL=$HOME/.kludge/slm/out/llama3.2-3b-vanilla/model.gguf cargo test --release -p kludge-core --bin kludge measure_local_chat -- --ignored --nocapture`
#[cfg(feature = "bundled-llm")]
#[test]
#[ignore]
fn measure_local_chat() {
    let Some(model) = std::env::var_os("KLUDGE_SLM_MODEL") else {
        eprintln!("measure_local_chat: set KLUDGE_SLM_MODEL to a GGUF");
        return;
    };
    let budgets = std::env::var("KLUDGE_SLM_BUDGETS").unwrap_or_else(|_| "400,700,1000".into());
    let runs = std::env::var("KLUDGE_SLM_RUNS").unwrap_or_else(|_| "3".into());
    let compute = std::env::var("KLUDGE_SLM_COMPUTE").unwrap_or_else(|_| "auto".into());
    let dir = temp("measure-chat");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let env = env_over(&dir, rt.handle().clone(), "[router.local]\nmax_tokens = 512\n");
    let model = model.to_string_lossy().into_owned();
    for (set, b) in [("chat", budgets.as_str()), ("tests", "700")] {
        let mut inp = std::io::Cursor::new(Vec::<u8>::new());
        let mut display = Vec::new();
        let mut io = Io {
            input: &mut inp,
            display: &mut display,
        };
        let out = run_verb(
            &env,
            &s(&[
                "bench", "--model", &model, "--set", set, "--budgets", b, "--runs", &runs, "--compute", &compute,
            ]),
            &mut io,
        );
        eprintln!("== {set}\n{}{}", out.stdout, out.notes.join("\n"));
        assert_eq!(out.code(), 0);
    }
}

#[test]
fn utc_stamps_and_percentiles() {
    assert_eq!(super::utc_stamp(0), "19700101T000000Z");
    assert_eq!(super::utc_stamp(1_793_581_200), "20261102T010000Z");
    assert_eq!(super::percentile(&[3.0, 1.0, 2.0], 50.0), 2.0);
    assert_eq!(super::percentile(&[1.0, 2.0, 3.0, 4.0], 95.0), 4.0);
    assert_eq!(super::percentile(&[], 50.0), 0.0);
}

/// help-accuracy test 1: `slm recall` over a fixture corpus - the exact
/// recall, MRR@20 and empty counts, and the `--json` shape.
#[test]
fn recall_counts_hits_misses_and_empties() {
    use super::recall::{RecallItem, measure, report_json};
    use crate::help_corpus::{HelpIndex, RetrievalParams};
    let params = RetrievalParams {
        max_excerpts: 1,
        ..RetrievalParams::default()
    };
    let ix = HelpIndex::with_params(crate::help_corpus::tests::fixture_chunks(), &[], params.clone());
    let item = |id: &str, q: &str, src: &str, a: &str| RecallItem {
        id: id.into(),
        q: q.into(),
        source: src.into(),
        answer: a.into(),
    };
    let items = vec![
        // Found first.
        item("a", "how do I fold all hunks", "fx:guide.md#Folding", "Press `zM`."),
        // Second behind Branches: ranked, not packed (one excerpt).
        item(
            "b",
            "rename a branch then send the request",
            "fx:guide.md#Sending",
            "Use the `URL bar`.",
        ),
        // Nothing matches: no excerpt at all.
        item("c", "zzqx", "fx:guide.md#Sending", "No keys."),
    ];
    let r = measure(&ix, &items, &|_| None, 700);
    assert_eq!((r.hits, r.empty, r.results.len()), (1, 1, 3));
    assert!((r.recall() - 1.0 / 3.0).abs() < 1e-9);
    assert!((r.mrr - 0.5).abs() < 1e-9, "(1 + 1/2 + 0) / 3: {}", r.mrr);
    assert!(!r.semantic, "no vectors");
    let ranks: Vec<Option<usize>> = r.results.iter().map(|x| x.rank).collect();
    assert_eq!(ranks, [Some(1), Some(2), None]);
    // The answer's keys reached the model: a's `zM` yes, b's `URL bar` no
    // (Branches was packed), c names none.
    let keys: Vec<Option<bool>> = r.results.iter().map(|x| x.keys_found).collect();
    assert_eq!(keys, [Some(true), Some(false), None]);
    assert_eq!((r.keys_items, r.keys_hits), (2, 1));
    // A key is matched whole, never inside a word.
    use super::recall::has_key;
    assert!(!has_key("stage the hunk", "s"));
    assert!(has_key("`s/u` - stage / unstage", "s"));
    assert!(has_key("fold with zM.", "zM"));
    assert!(!has_key("zMx", "zM"));
    assert!(has_key("press <leader> r d here", "<leader> r d"));
    let v = report_json(&r, &params, 700, ix.chunks.len());
    assert_eq!(v["items"], 3);
    assert_eq!(v["hits"], 1);
    assert_eq!(v["empty"], 1);
    assert_eq!(v["budget"], 700);
    assert_eq!(v["params"]["max_excerpts"], 1);
    assert_eq!(v["hit_ids"], serde_json::json!(["a"]));
    assert_eq!((v["keys_items"].as_u64(), v["keys_hits"].as_u64()), (Some(2), Some(1)));
    let misses = v["misses"].as_array().unwrap();
    assert_eq!(misses.len(), 2);
    assert_eq!(misses[0]["id"], "b");
    assert_eq!(misses[0]["rank"], 2);
    assert_eq!(misses[0]["got"], serde_json::json!(["fx > Guide > Branches"]));
    assert_eq!(misses[1]["id"], "c");
    assert_eq!(misses[1]["empty"], true);
    assert_eq!(misses[1]["rank"], serde_json::Value::Null);

    // The verb over the shipped sets (the hash embedder): one row per
    // set, the eval set without `--skip`'s items as its own row.
    let rt = tokio::runtime::Runtime::new().unwrap();
    let dir = temp("recall");
    let env = env_over(&dir, rt.handle().clone(), "");
    let mut inp = std::io::Cursor::new(Vec::<u8>::new());
    let mut display = Vec::new();
    let mut io = Io {
        input: &mut inp,
        display: &mut display,
    };
    let out = run_verb(&env, &s(&["recall", "--keys", "2", "--skip", "c03,c06", "--json"]), &mut io);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    let sets: Vec<&str> = v["sets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["set"].as_str().unwrap())
        .collect();
    assert_eq!(sets, ["dev", "dev-guides", "eval", "eval-skip"]);
    let n = |set: &str| {
        v["sets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["set"] == set)
            .unwrap()["items"]
            .as_u64()
            .unwrap()
    };
    assert_eq!(n("eval") - n("eval-skip"), 2);
    assert_eq!(v["embedder"], "ollama:nomic-embed-text", "the config's");
    assert!(v["lexical_only"].is_null(), "hash vectors: {}", v["lexical_only"]);
    assert!(v["question_index"]["questions"].as_u64().unwrap() >= 1000);
    let runs = v["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 4);
    for r in runs {
        for k in ["set", "params", "budget", "recall", "mrr20", "empty", "misses", "hit_ids"] {
            assert!(!r[k].is_null(), "{k}: {r}");
        }
        assert_eq!(r["semantic"], true);
        assert_eq!(r["empty"], 0, "every help question gets excerpts");
    }
    // A sweep: one row per setting.
    let out = run_verb(
        &env,
        &s(&["recall", "--set", "dev", "--keys", "0", "--vec-weight", "0.2,0.4", "--json"]),
        &mut io,
    );
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(v["runs"].as_array().unwrap().len(), 4, "2 settings x (dev, dev-guides)");
    // An unknown eval id is refused.
    let out = run_verb(&env, &s(&["recall", "--skip", "c999"]), &mut io);
    assert_eq!(out.code(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// help-accuracy test 4: the shipped question index parses, every source
/// resolves, and no question near-duplicates an eval one - a seeded bad
/// line is refused, naming both.
#[test]
fn the_queries_set_parses_and_never_near_duplicates_the_eval() {
    use super::sets;
    let eval = sets::parse_chat_eval(sets::CHAT_EVAL, "chat-eval.jsonl").unwrap();
    let text = crate::help_corpus::HELP_QUERIES;
    let lines = sets::parse_queries(text, "help-queries.jsonl", &eval).unwrap();
    assert!(lines.len() >= 400, "{}", lines.len());
    assert!(lines.iter().map(|l| l.q.len()).sum::<usize>() >= 1000);
    let docs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/slm");
    assert_eq!(
        std::fs::read_to_string(docs.join("help-queries.jsonl")).unwrap(),
        text,
        "the binary's copy is the file"
    );
    let first = text.lines().next().unwrap();
    let e0 = &eval[0];
    let near = format!("{} please", e0.q);
    assert!(sets::jaccard(&near, &e0.q) >= super::dataset_chat::NEAR_DUP);
    let bad = format!(
        "{first}\n{{\"source\": \"ref:Git tab > Git - Preview pane\", \"q\": [\"collapse the diff\", \"{near}\"]}}\n"
    );
    let e = sets::parse_queries(&bad, "q.jsonl", &eval).unwrap_err();
    assert!(e.starts_with("q.jsonl:2: "), "{e}");
    assert!(e.contains(&e0.id) && e.contains(&e0.q) && e.contains(&near), "{e}");
    for (line, want) in [
        (
            r#"{"source": "docs/guides/git.md#No such heading", "q": ["x"]}"#,
            "names no section",
        ),
        (r#"{"source": "ref:Global keys > Global", "q": []}"#, "`q` is empty"),
        (r#"{"source": "ref:Global keys > Global", "q": "one"}"#, "not a list"),
        (r#"{"q": ["x"]}"#, "`source` is missing"),
    ] {
        let e = sets::parse_queries(line, "q.jsonl", &eval).unwrap_err();
        assert!(e.starts_with("q.jsonl:1: ") && e.contains(want), "{want}: {e}");
    }
}

/// MEASUREMENT (ignored): `kludge slm recall` (both sets, the default
/// budget) over the shipped corpus with the real bundled BGE small model.
/// `KLUDGE_KEYS_MODEL_DIR` = the models root holding `bge-small-en-v1.5/`;
/// skipped when unset.
/// `KLUDGE_KEYS_MODEL_DIR=$HOME/.kludge/slm/tools/bundled/models cargo test -p kludge-core --bin kludge measure_help_recall -- --ignored --nocapture`
#[test]
#[ignore]
fn measure_help_recall() {
    let Some(models) = std::env::var_os("KLUDGE_KEYS_MODEL_DIR") else {
        eprintln!("skipped: KLUDGE_KEYS_MODEL_DIR unset");
        return;
    };
    let mut cfg = kludge_config::EmbeddingsConfig {
        backend: kludge_config::EmbeddingBackend::Bundled,
        model: "bge-small-en-v1.5".into(),
        ..Default::default()
    };
    cfg.bundled.model_dir = models.to_string_lossy().into_owned();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let client = Arc::new(kludge_agents::embeddings::EmbeddingClient::new(cfg));
    let dir = temp("measure-recall");
    let mut env = env_over(&dir, rt.handle().clone(), "");
    env.embedder = Some(kludge_agents::embeddings::KgEmbedder::shared(
        client,
        rt.handle().clone(),
    ));
    let mut inp = std::io::Cursor::new(Vec::<u8>::new());
    let mut display = Vec::new();
    let mut io = Io {
        input: &mut inp,
        display: &mut display,
    };
    let out = run_verb(&env, &s(&["recall"]), &mut io);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    eprintln!("{}", out.stdout);
}
