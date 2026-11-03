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

    fn git(&self, args: &[&str], email: &str) -> Option<String> {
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
        repos: Vec::new(),
        all: false,
        since: None,
        author: None,
        holdout,
        max_chars,
        seed: 7,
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
    // chat / tests: refused with the reason (exit 1), not a usage error.
    let out = run_verb(&env, &s(&["eval", "--set", "chat", "--agent", "a"]), &mut io);
    assert_eq!(out.code(), 1);
    assert!(out.notes[0].contains("not callable headless"), "{:?}", out.notes);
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

/// `docs/slm/*-eval.jsonl` (the chat / tests sets, written at home in
/// phase B) have the fields `slm eval` would read: `question` + `answer`
/// (chat) or `function` + `test` (tests). None are shipped yet.
#[test]
fn the_shipped_slm_sets_parse() {
    let docs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/slm");
    let Ok(rd) = std::fs::read_dir(&docs) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        if !name.ends_with(".jsonl") {
            continue;
        }
        let want: &[&str] = if name.starts_with("chat") {
            &["question", "answer"]
        } else if name.starts_with("tests") {
            &["function", "test"]
        } else {
            &[]
        };
        for (i, l) in std::fs::read_to_string(&p).unwrap().lines().enumerate() {
            let v: serde_json::Value = serde_json::from_str(l).unwrap_or_else(|e| panic!("{name}:{}: {e}", i + 1));
            for k in want {
                assert!(v[*k].is_string(), "{name}:{}: no {k}", i + 1);
            }
        }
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
