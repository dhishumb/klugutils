//! Golden tests for the draft prompts (`draft_prompt.rs`). The files in
//! `src/draft_prompt_golden/` were written by the builders as they were
//! before the prompts moved (v5.19.0), so the move is held byte-equal.

use std::path::{Path, PathBuf};

use crate::ops::testutil::{dir, git, rt};

/// A repo with a first commit, then a staged change: `small` one file,
/// else 20 files of 60 new lines (both truncation caps hit).
pub(crate) fn staged_repo(tag: &str, small: bool) -> Option<PathBuf> {
    let d = dir(tag);
    git(&d, &["--version"])?;
    git(&d, &["init", "-q", "-b", "main"]).expect("init");
    git(&d, &["config", "user.name", "t"]).expect("config");
    git(&d, &["config", "user.email", "t@example.invalid"]).expect("config");
    git(&d, &["config", "commit.gpgsign", "false"]).expect("config");
    std::fs::create_dir_all(d.join("src")).unwrap();
    std::fs::write(d.join("src/lib.rs"), "pub const RETRIES: u32 = 5;\n").unwrap();
    git(&d, &["add", "-A"]).expect("add");
    git(&d, &["commit", "-q", "-m", "first"]).expect("commit");
    if small {
        std::fs::write(
            d.join("src/lib.rs"),
            "/// How often a request is retried.\npub const RETRIES: u32 = 3;\n",
        )
        .unwrap();
    } else {
        for f in 0..20 {
            let body: String = (0..60)
                .map(|i| format!("pub fn f{f}_{i}() -> u32 {{ {i} }}\n"))
                .collect();
            std::fs::write(d.join(format!("src/m{f:02}.rs")), body).unwrap();
        }
    }
    git(&d, &["add", "-A"]).expect("add");
    Some(d)
}

/// `git diff --cached --stat` and the diff, as the commit builder reads them.
pub(crate) fn staged_stat_and_diff(d: &Path) -> (String, String) {
    let stat = git(d, &["diff", "--cached", "--stat", "--no-color"]).unwrap();
    let diff = git(d, &["diff", "--cached", "--no-color", "--no-ext-diff"]).unwrap();
    (stat.trim().to_string(), diff)
}

/// The diff a fake `gh pr diff 7` prints.
pub(crate) fn pr_diff_fixture() -> String {
    let mut s = String::new();
    for f in 0..12 {
        s.push_str(&format!(
            "diff --git a/src/f{f}.rs b/src/f{f}.rs\nindex 1111111..2222222 100644\n--- a/src/f{f}.rs\n+++ b/src/f{f}.rs\n@@ -1,3 +1,30 @@\n"
        ));
        for i in 0..30 {
            s.push_str(&format!("+let x{i} = {f};\n"));
        }
    }
    s
}

/// The PR-description builder's fixture input.
pub(crate) fn pr_input_fixture() -> crate::pr_draft::DraftInput {
    crate::pr_draft::DraftInput {
        base: "main".into(),
        head: "feature/retries".into(),
        commits: vec![
            "abc1234 cap retries at three".into(),
            "def5678 document the retry constant".into(),
        ],
        stat: " src/lib.rs | 3 ++-\n Cargo.lock | 4 ++--\n 2 files changed, 4 insertions(+), 3 deletions(-)\n".into(),
        diff: "diff --git a/src/lib.rs b/src/lib.rs\nindex 1111111..2222222 100644\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1,2 @@\n-pub const RETRIES: u32 = 5;\n+/// How often a request is retried.\n+pub const RETRIES: u32 = 3;\ndiff --git a/Cargo.lock b/Cargo.lock\nindex 3333333..4444444 100644\n--- a/Cargo.lock\n+++ b/Cargo.lock\n@@ -1,2 +1,2 @@\n-version = 1\n+version = 2\n".into(),
        no_range: false,
    }
}

/// A `gh` on a temp `PATH` that prints [`pr_diff_fixture`] for `pr diff`.
pub(crate) fn fake_gh_path(tag: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir(&format!("{tag}-bin"));
    std::fs::write(bin.join("diff.txt"), pr_diff_fixture()).unwrap();
    let script = format!("#!/bin/sh\ncat '{}'\n", bin.join("diff.txt").display());
    let gh = bin.join("gh");
    std::fs::write(&gh, script).unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    )
}

pub(crate) fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/draft_prompt_golden")
}

fn golden(name: &str) -> String {
    std::fs::read_to_string(golden_dir().join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// The commit prompt, byte-equal to the pre-move builder's output on the
/// recorded stat / diff (pure: no `git` involved), and the builder over a
/// live fixture repo equal to the function over that repo's own diff.
#[test]
fn commit_user_prompt_matches_the_old_builder() {
    use crate::draft_prompt::{COMMIT_SYSTEM_PROMPT, DiffBudget, commit_user_prompt};
    for name in ["commit_small", "commit_large"] {
        let stat = golden(&format!("{name}.stat"));
        let diff = golden(&format!("{name}.diff"));
        assert_eq!(
            commit_user_prompt(&stat, &diff, DiffBudget::COPILOT),
            golden(&format!("{name}.txt")),
            "{name}"
        );
    }
    assert_eq!(COMMIT_SYSTEM_PROMPT, golden("commit_system.txt"));
    let r = rt();
    for (name, small) in [("commit_small", true), ("commit_large", false)] {
        let Some(repo) = staged_repo(&format!("golden-live-{name}"), small) else {
            eprintln!("skipped live half: no git");
            return;
        };
        let (stat, diff) = staged_stat_and_diff(&repo);
        assert_eq!(
            r.block_on(crate::build_commit_prompt(&repo)).unwrap(),
            commit_user_prompt(&stat, &diff, DiffBudget::COPILOT)
        );
        let _ = std::fs::remove_dir_all(&repo);
    }
}

#[test]
fn pr_prompts_match_the_old_builders() {
    use crate::draft_prompt::*;
    assert_eq!(pr_description_prompt(&pr_input_fixture()), golden("pr_description.txt"));
    assert_eq!(PR_DESCRIPTION_SYSTEM_PROMPT, golden("pr_description_system.txt"));
    assert_eq!(crate::pr_draft::SYSTEM_PROMPT, PR_DESCRIPTION_SYSTEM_PROMPT);
    assert_eq!(pr_comment_user_prompt(7, &pr_diff_fixture()).unwrap(), golden("pr_comment.txt"));
    assert_eq!(PR_COMMENT_SYSTEM_PROMPT, golden("pr_comment_system.txt"));
    assert_eq!(PR_APPROVE_SYSTEM_PROMPT, golden("pr_approve_system.txt"));
    assert!(pr_comment_user_prompt(7, "").is_err());
    // Through the tab's builder and a fake `gh`.
    let Some(repo) = staged_repo("golden-live-pr-comment", true) else {
        return;
    };
    let path = fake_gh_path("golden-live-pr-comment");
    let p = rt()
        .block_on(crate::git::cmd::with_child_env(
            vec![("PATH".into(), path)],
            crate::build_pr_comment_prompt(&repo, 7),
        ))
        .unwrap();
    assert_eq!(p, golden("pr_comment.txt"));
    let _ = std::fs::remove_dir_all(&repo);
}

/// `n` files whose diff is the same one-line change.
fn same_change_diff(n: usize) -> String {
    let mut s = String::new();
    for f in 0..n {
        s.push_str(&format!(
            "diff --git a/pkg/m{f:02}.py b/pkg/m{f:02}.py\nindex 1111111..2222222 100644\n--- a/pkg/m{f:02}.py\n+++ b/pkg/m{f:02}.py\n@@ -1,3 +1,3 @@\n import os\n-VERSION = \"1.2.0\"\n+VERSION = \"1.3.0\"\n x = 1\n"
        ));
    }
    s
}

#[test]
fn identical_hunks_across_files_collapse_to_one() {
    use crate::draft_prompt::*;
    let diff = same_change_diff(30);
    let c = collapse_repeated_hunks(&diff);
    let headers: Vec<&str> = c.lines().filter(|l| l.starts_with(SAME_CHANGE)).collect();
    assert_eq!(
        headers,
        ["same change in 30 files: pkg/m00.py, pkg/m01.py, pkg/m02.py, ... (+27)"]
    );
    assert_eq!(c.matches("@@ -1,3 +1,3 @@").count(), 1, "{c}");
    assert_eq!(c.matches("+VERSION = \"1.3.0\"").count(), 1);
    assert!(!c.contains("diff --git"), "no file kept a hunk of its own: {c}");
    let size = change_size(&diff);
    assert_eq!(size.lines, 2, "the distinct change is one line out, one in");
    assert_eq!(size.files, 30);
    // The local commit prompt carries the collapsed hunk; Copilot's the
    // whole diff, as before.
    let stat = " 30 files changed, 30 insertions(+), 30 deletions(-)";
    let local = commit_user_prompt(stat, &diff, DiffBudget::local(400));
    assert!(local.contains("same change in 30 files"), "{local}");
    let copilot = commit_user_prompt(stat, &diff, DiffBudget::COPILOT);
    assert!(!copilot.contains("same change in"));
    assert_eq!(copilot.matches("diff --git").count(), 30, "every copy, as before");
    // The local budget's shape is held too (a regression golden).
    assert_eq!(local, golden("commit_local_collapse.txt"));
}

#[test]
fn different_hunks_never_collapse() {
    use crate::draft_prompt::*;
    let mut diff = String::new();
    for f in 0..3 {
        diff.push_str(&format!(
            "diff --git a/m{f}.rs b/m{f}.rs\n--- a/m{f}.rs\n+++ b/m{f}.rs\n@@ -1 +1 @@\n-let a = {f};\n+let a = {};\n",
            f + 10
        ));
    }
    assert_eq!(collapse_repeated_hunks(&diff), diff);
    assert_eq!(change_size(&diff), ChangeSize { lines: 6, files: 3 });
    // One shared hunk among different ones: only the shared one groups.
    let mut mixed = same_change_diff(2);
    mixed.push_str(&diff);
    let c = collapse_repeated_hunks(&mixed);
    assert_eq!(c.matches(SAME_CHANGE).count(), 1);
    assert_eq!(c.matches("diff --git").count(), 3, "{c}");
    assert_eq!(change_size(&mixed).lines, 2 + 6);
}

#[test]
fn lockfiles_and_binaries_are_left_out_of_the_size() {
    use crate::draft_prompt::*;
    let diff = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1,2 @@\n-x\n+y\n+z\n\
diff --git a/Cargo.lock b/Cargo.lock\n--- a/Cargo.lock\n+++ b/Cargo.lock\n@@ -1,3 +1,3 @@\n-version = \"5.19.0\"\n+version = \"6.0.0\"\n-a\n+b\n\
diff --git a/web/package-lock.json b/web/package-lock.json\n--- a/web/package-lock.json\n+++ b/web/package-lock.json\n@@ -1 +1 @@\n-1\n+2\n\
diff --git a/yarn.lock b/yarn.lock\n--- a/yarn.lock\n+++ b/yarn.lock\n@@ -1 +1 @@\n-1\n+2\n\
diff --git a/img/logo.png b/img/logo.png\nindex 1111111..2222222 100644\nBinary files a/img/logo.png and b/img/logo.png differ\n";
    assert_eq!(change_size(diff), ChangeSize { lines: 3, files: 1 });
    assert!(is_lockfile("uv.lock") && is_lockfile("a/b/poetry.lock") && is_lockfile("pnpm-lock.yaml"));
    assert!(!is_lockfile("src/lock.rs"));
}

#[test]
fn the_local_skip_rule_names_its_reason() {
    use crate::draft_prompt::*;
    let cfg = kludge_config::LocalLlmConfig::default();
    let big = ChangeSize { lines: 412, files: 9 };
    assert_eq!(local_skip_reason(Some(big), &cfg).as_deref(), Some("412 lines > 400 local"));
    assert_eq!(local_skip_reason(Some(ChangeSize { lines: 400, files: 1 }), &cfg), None);
    assert_eq!(local_skip_reason(None, &cfg), None, "an approval has no size");
    let off = kludge_config::LocalLlmConfig {
        max_change_lines: 0,
        ..cfg
    };
    assert_eq!(local_skip_reason(Some(big), &off), None, "0 = no limit");
}

#[test]
fn the_buckets_and_what_the_size_leaves_out() {
    use crate::draft_prompt::*;
    assert_eq!(size_bucket(150, 400), SizeBucket::Small);
    assert_eq!(size_bucket(151, 400), SizeBucket::Mid);
    assert_eq!(size_bucket(400, 400), SizeBucket::Mid);
    assert_eq!(size_bucket(401, 400), SizeBucket::Large);
    assert_eq!(size_bucket(9_000, 0), SizeBucket::Mid, "0 = no limit");
    assert_eq!(SizeBucket::Large.word(), "large");
    // A secret file's hunks, a minified file and a source map are not
    // counted; the source file is.
    let hunk = |p: &str, n: usize| {
        let mut d = format!("diff --git a/{p} b/{p}\n--- a/{p}\n+++ b/{p}\n@@ -0,0 +1,{n} @@\n");
        for i in 0..n {
            d.push_str(&format!("+{p} line {i}\n"));
        }
        d
    };
    let diff = [hunk("src/a.rs", 3), hunk(".env", 50), hunk("dist/app.min.js", 40), hunk("dist/app.js.map", 30)].concat();
    assert_eq!(change_size(&diff), ChangeSize { lines: 3, files: 1 });
}

mod walk {
    //! `run_body_draft`'s role walk, end to end on the tab's own agent path.
    use super::*;
    use crate::{DraftMsg, DraftPrompts, run_body_draft};
    use kludge_config::{AgentConfig, LocalLlmConfig};

    /// A fake ollama on a loopback port answering one `/api/chat` with
    /// one token, then done. The returned flag says whether it was hit.
    fn fake_ollama(token: &str) -> (String, std::sync::Arc<std::sync::atomic::AtomicBool>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let hit = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let h2 = hit.clone();
        let body = format!(
            "{{\"message\":{{\"content\":\"{token}\"}},\"done\":false}}\n{{\"done\":true}}\n"
        );
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = l.accept() {
                h2.store(true, std::sync::atomic::Ordering::SeqCst);
                let mut buf = [0u8; 65536];
                let _ = s.read(&mut buf);
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (url, hit)
    }

    fn agent(name: &str, kind: &str, model: Option<String>) -> AgentConfig {
        AgentConfig {
            name: name.into(),
            kind: kind.into(),
            model,
            roles: vec!["commit".into()],
            ..Default::default()
        }
    }

    /// The tiny fixture model on disk, for a real `local` agent.
    fn tiny_model(tag: &str) -> PathBuf {
        let d = dir(&format!("walk-{tag}"));
        let p = d.join("tiny.gguf");
        aalpaca_lite::fixture::write_tiny_llama(&p, 7, Some(aalpaca_lite::fixture::LLAMA3_TEMPLATE))
            .unwrap();
        p
    }

    fn prompts(lines: usize) -> DraftPrompts {
        DraftPrompts {
            general: "GENERAL prompt".into(),
            local: "the tether".into(),
            size: Some(crate::draft_prompt::ChangeSize { lines, files: 1 }),
            label: "commit",
            ground: None,
        }
    }

    /// Run the walk; every message it sent, the deltas joined.
    fn walk(holders: Vec<AgentConfig>, p: DraftPrompts, rescue: &str) -> (Vec<String>, String) {
        walk_with(holders, p, rescue, LocalLlmConfig::default())
    }

    /// [`walk`] under `local` (`[router.local]`: the limit, the guard).
    fn walk_with(
        holders: Vec<AgentConfig>,
        p: DraftPrompts,
        rescue: &str,
        local: LocalLlmConfig,
    ) -> (Vec<String>, String) {
        // The tiny model's window is 256 tokens: a reply of the default
        // 512 would leave no room for any prompt (6.3's exact check
        // refuses a prompt over `window - max_tokens`). Every test here
        // sets the same, so the process-wide settings never disagree.
        kludge_agents::local::configure(kludge_agents::local::LocalSettings {
            config: LocalLlmConfig {
                max_tokens: 8,
                ..LocalLlmConfig::default()
            },
            models_dir: std::env::temp_dir(),
        });
        let (tx, rx) = std::sync::mpsc::channel();
        let r = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        r.block_on(run_body_draft(
            p,
            "SYSTEM",
            holders,
            local,
            rescue.into(),
            "rescue-model".into(),
            tx,
            kludge_tab_api::SessionCtx::from_process_env(),
        ));
        let mut notices = Vec::new();
        let mut text = String::new();
        while let Ok(m) = rx.try_recv() {
            match m {
                DraftMsg::Notice(n) | DraftMsg::Error(n) => notices.push(n),
                DraftMsg::Delta(d) => text.push_str(&d),
                DraftMsg::Done => {}
            }
        }
        (notices, text)
    }

    #[test]
    fn a_failed_first_role_holder_falls_to_the_second() {
        let (rescue, hit) = fake_ollama("RESCUED");
        let missing = dir("walk-missing").join("absent.gguf");
        let holders = vec![
            agent("local", "local", Some(missing.display().to_string())),
            agent("echo", "echo", None),
        ];
        let (notices, text) = walk(holders, prompts(10), &rescue);
        assert!(
            notices
                .iter()
                .any(|n| n == "local failed (local: no model (kludge fetch-models --llm)) - trying echo"),
            "{notices:?}"
        );
        assert!(text.contains("GENERAL"), "echo drafted from the general prompt: {text:?}");
        assert!(!text.contains("RESCUED"));
        assert!(!hit.load(std::sync::atomic::Ordering::SeqCst), "the rescue was never reached");
    }

    #[test]
    fn a_large_distinct_change_skips_local_for_copilot() {
        let (rescue, hit) = fake_ollama("RESCUED");
        let holders = vec![
            agent("local", "local", Some(tiny_model("skip").display().to_string())),
            agent("copilot", "echo", None),
        ];
        let (notices, text) = walk(holders, prompts(412), &rescue);
        assert_eq!(
            notices,
            ["commit: copilot (412 lines > 400 local)"]
        );
        assert!(text.contains("GENERAL"), "{text:?}");
        assert!(!hit.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn a_large_change_with_only_local_holding_the_role_still_drafts_locally() {
        let (rescue, hit) = fake_ollama("RESCUED");
        let model = tiny_model("only");
        let holders = vec![agent("local", "local", Some(model.display().to_string()))];
        let (notices, text) = walk(holders, prompts(5_000), &rescue);
        assert!(notices.is_empty(), "{notices:?}");
        assert!(!text.is_empty(), "the tiny model drafted");
        assert!(!text.contains("RESCUED"));
        assert!(!hit.load(std::sync::atomic::Ordering::SeqCst));
    }

    /// An echo agent the walk treats as the local model
    /// (`KLUDGE_TEST_AS_LOCAL`): no model needed, it echoes its prompt.
    fn fake_local(name: &str) -> AgentConfig {
        let mut a = agent(name, "echo", None);
        a.env.insert("KLUDGE_TEST_AS_LOCAL".into(), "1".into());
        a.env.insert("KLUDGE_ECHO_DELAY_MS".into(), "0".into());
        a.roles = vec!["commit".into(), "pr_comment".into()];
        a
    }

    fn frontier(name: &str) -> AgentConfig {
        let mut a = agent(name, "echo", None);
        a.env.insert("KLUDGE_ECHO_DELAY_MS".into(), "0".into());
        a.roles = vec!["commit".into(), "pr_comment".into()];
        a
    }

    const DIFF: &str = "diff --git a/src/app.rs b/src/app.rs\n--- a/src/app.rs\n+++ b/src/app.rs\n@@ -1 +1 @@\n-fn main() {}\n+fn main() { run_once(); }\n";

    /// A PR draft's prompts: the local holder echoes `local`, the frontier
    /// `general`; grounded against [`DIFF`].
    fn pr_prompts(local: &str, lines: usize) -> DraftPrompts {
        DraftPrompts {
            general: "FRONTIER prompt".into(),
            local: local.into(),
            size: Some(crate::draft_prompt::ChangeSize { lines, files: 1 }),
            label: "pr",
            ground: Some((DIFF.into(), " src/app.rs | 2 +-".into())),
        }
    }

    /// `max_change_lines` routes: a local holder drafts a change at the
    /// limit, the frontier one past it (the status line names who and
    /// why), and the same limit holds for commits.
    #[test]
    fn max_change_lines_routes_local_then_the_frontier() {
        let (rescue, hit) = fake_ollama("RESCUED");
        let holders = || vec![fake_local("local"), frontier("copilot")];
        let (notices, text) = walk(holders(), pr_prompts("the change calls run_once() in src/app.rs", 400), &rescue);
        assert!(notices.is_empty(), "{notices:?}");
        assert!(text.contains("run_once() in src/app.rs") && !text.contains("FRONTIER"), "{text:?}");
        let (notices, text) = walk(holders(), pr_prompts("local", 412), &rescue);
        assert_eq!(notices, ["pr: copilot (412 lines > 400 local)"]);
        assert!(text.contains("FRONTIER"), "{text:?}");
        let tight = LocalLlmConfig {
            max_change_lines: 100,
            ..LocalLlmConfig::default()
        };
        let (notices, _) = walk_with(holders(), prompts(150), &rescue, tight);
        assert_eq!(notices, ["commit: copilot (150 lines > 100 local)"]);
        assert!(!hit.load(std::sync::atomic::Ordering::SeqCst));
    }

    /// `pr_guard`: a local draft naming a file and a function the diff
    /// lacks is not shown - the frontier drafts it, the status line says
    /// why; a grounded one is shown as it is; with the guard off, or no
    /// holder after the local one, the local draft is shown (the latter
    /// with a warning naming the references).
    #[test]
    fn the_pr_guard_redrafts_an_ungrounded_local_draft_once() {
        let (rescue, hit) = fake_ollama("RESCUED");
        let holders = || vec![fake_local("local"), frontier("copilot")];
        let bad = "adds retry_backoff() to src/net/client.rs";
        let (notices, text) = walk(holders(), pr_prompts(bad, 20), &rescue);
        assert_eq!(
            notices,
            ["pr: copilot (local draft named retry_backoff, src/net/client.rs - not in the diff)"]
        );
        assert!(text.contains("FRONTIER") && !text.contains("retry_backoff"), "{text:?}");
        // Grounded: the local draft stands.
        let good = "calls run_once() from main in src/app.rs";
        let (notices, text) = walk(holders(), pr_prompts(good, 20), &rescue);
        assert!(notices.is_empty(), "{notices:?}");
        assert!(text.contains(good) && !text.contains("FRONTIER"), "{text:?}");
        // The guard off: raw local drafts.
        let off = LocalLlmConfig {
            pr_guard: false,
            ..LocalLlmConfig::default()
        };
        let (notices, text) = walk_with(holders(), pr_prompts(bad, 20), &rescue, off);
        assert!(notices.is_empty() && text.contains(bad), "{notices:?} {text:?}");
        // No holder after the local one: shown, with the warning.
        let (notices, text) = walk(vec![fake_local("local")], pr_prompts(bad, 20), &rescue);
        assert_eq!(
            notices,
            ["pr: local's draft names retry_backoff, src/net/client.rs - not in the diff, check it"]
        );
        assert!(text.contains(bad), "{text:?}");
        // A commit draft is never guarded.
        let mut commit = prompts(10);
        commit.local = bad.into();
        let (notices, text) = walk(holders(), commit, &rescue);
        assert!(notices.is_empty() && text.contains(bad), "{notices:?} {text:?}");
        assert!(!hit.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn with_no_role_holder_the_ollama_rescue_still_runs() {
        let (rescue, hit) = fake_ollama("RESCUED");
        let (notices, text) = walk(Vec::new(), prompts(10), &rescue);
        assert_eq!(text, "RESCUED", "{notices:?}");
        assert!(hit.load(std::sync::atomic::Ordering::SeqCst));
    }
}

/// One-off for the new local-budget golden (no pre-move builder had one):
/// `GOLDEN_WRITE=1 cargo test -p kludge-tab-git write_local_golden -- --ignored`.
#[test]
#[ignore]
fn write_local_golden() {
    if std::env::var("GOLDEN_WRITE").is_err() {
        return;
    }
    let diff = same_change_diff(30);
    let stat = " 30 files changed, 30 insertions(+), 30 deletions(-)";
    let p = crate::draft_prompt::commit_user_prompt(
        stat,
        &diff,
        crate::draft_prompt::DiffBudget::local(400),
    );
    std::fs::write(golden_dir().join("commit_local_collapse.txt"), p).unwrap();
}

/// A secret file's hunks never reach a draft prompt (commit, PR comment,
/// ship): its header stays with the withheld line, every other file's
/// hunks are kept; a diff with no secret file is unchanged.
#[test]
fn secret_files_hunks_are_withheld_from_every_draft_prompt() {
    use crate::draft_prompt::{
        DiffBudget, SECRET_DIFF_WITHHELD, commit_user_prompt, pr_comment_user_prompt,
        withhold_secret_files,
    };
    let diff = "diff --git a/src/app.py b/src/app.py\n@@ -1 +1 @@\n-a\n+b\n\
                diff --git a/.env b/.env\n@@ -1 +1 @@\n-API_KEY=old-fake\n+API_KEY=sk-fake-1\n\
                diff --git a/certs/a.pem b/certs/b.pem\nrename from certs/a.pem\n";
    let w = withhold_secret_files(diff);
    assert!(w.contains("+b") && w.contains("diff --git a/.env b/.env"), "{w}");
    assert!(!w.contains("sk-fake-1") && !w.contains("old-fake"), "{w}");
    assert_eq!(w.matches(SECRET_DIFF_WITHHELD).count(), 2, "{w}");
    let plain = "diff --git a/x b/x\n@@ -1 +1 @@\n-a\n+b";
    assert!(matches!(withhold_secret_files(plain), std::borrow::Cow::Borrowed(_)));
    for p in [
        commit_user_prompt(" .env | 2 +-", diff, DiffBudget::COPILOT),
        pr_comment_user_prompt(7, diff).unwrap(),
        crate::ship::commit_prompt("main", "", diff),
    ] {
        assert!(!p.contains("sk-fake-1"), "{p}");
        assert!(p.contains(SECRET_DIFF_WITHHELD), "{p}");
    }
}
