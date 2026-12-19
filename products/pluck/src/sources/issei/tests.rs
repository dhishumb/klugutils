//! The Issei source against a fake `issei` (no process is started) that
//! answers from the fixtures measured on a scratch store, and the live
//! tests against the real Issei on a scratch store (`#[ignore]`).

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use super::*;
use crate::command::{Failure, Output, Pipe};

const LIST: &str = include_str!("../testdata/issei-list.json");
const ENV_SHOW: &str = include_str!("../testdata/issei-env-show.json");
const ENV_REVEAL: &str = include_str!("../testdata/issei-env-show-reveal.json");
const PROFILES: &str = include_str!("../testdata/issei-profile-list.json");
const STORIES: &str = include_str!("../testdata/issei-story-list.json");
const STORY: &str = include_str!("../testdata/issei-story-show.json");
const LINT: &str = include_str!("../testdata/issei-lint.json");
const DOCTOR: &str = include_str!("../testdata/issei-doctor.json");
const HELP: &str = include_str!("../testdata/issei-help.txt");
const LAUNCH: &str = include_str!("../testdata/issei-launch.jsonl");
const LAUNCH_FAIL: &str = include_str!("../testdata/issei-launch-fail.jsonl");
const LAUNCH_WARN: &str = include_str!("../testdata/issei-launch-warn.jsonl");
const LAUNCH_WARN_ERR: &str = include_str!("../testdata/issei-launch-warn.txt");
const UNKNOWN_VERB: &str = include_str!("../testdata/issei-unknown-verb.txt");
const UNKNOWN_FLAG: &str = include_str!("../testdata/issei-unknown-flag.txt");
const RESTORE_DRY: &str = include_str!("../testdata/issei-restore-dry.json");
const RESTORE_DRY_OWNERLESS: &str = include_str!("../testdata/issei-restore-dry-ownerless.json");
const RESTORE_NONE: &str = include_str!("../testdata/issei-restore-none.json");
const RESTORE_RUN: &str = include_str!("../testdata/issei-restore-run.json");
const RESTORE_NO_RUN: &str = include_str!("../testdata/issei-restore-no-run.txt");
const RESTORE_LOST: &str = include_str!("../testdata/issei-restore-lost.json");
const RESTORE_LOST_DRY: &str = include_str!("../testdata/issei-restore-lost-dry.json");
const RESTORE_DRY_LIVE: &str = include_str!("../testdata/issei-restore-dry-live.json");
const STATES_DRY: &str = include_str!("../testdata/issei-restore-states-dry.json");
const STATES: &str = include_str!("../testdata/issei-restore-states.json");
const STATES_AFTER: &str = include_str!("../testdata/issei-restore-states-after.json");
const STATES_UNWRITABLE: &str = include_str!("../testdata/issei-restore-states-unwritable.json");
const OUTCOME_DRY: &str = include_str!("../testdata/issei-restore-outcomes-dry.json");
const OUTCOME_RESTORE: &str = include_str!("../testdata/issei-restore-outcomes.json");
const OUTCOME_AFTER: &str = include_str!("../testdata/issei-restore-outcomes-after.json");
const STATES_UNWRITABLE_AFTER: &str =
    include_str!("../testdata/issei-restore-states-unwritable-after.json");
const ENV_SET: &str = include_str!("../testdata/issei-env-set.json");
const LIST_18: &str = include_str!("../testdata/issei-list-1.8.json");
const APP_SET: &str = include_str!("../testdata/issei-app-set.json");
const APP_SET_INHERIT: &str = include_str!("../testdata/issei-app-set-inherit.json");
const ENV_UNSET: &str = include_str!("../testdata/issei-env-unset.json");
const FAIL_HELD: &str = include_str!("../testdata/issei-2.0.7-fail-held.jsonl");
const FAIL_UNCLAIMED: &str = include_str!("../testdata/issei-2.0.7-fail-unclaimed.jsonl");
const FAIL_PUTBACK: &str = include_str!("../testdata/issei-2.0.7-fail-putback.jsonl");
const PREFLIGHT_VENV: &str = include_str!("../testdata/issei-2.0.7-preflight-venv.jsonl");
/// Issei 2.1.0's venv output, written from its code (not measured).
const LIST_21: &str = include_str!("../testdata/issei-2.1-list.json");
const IMPORT_FAIL: &str = include_str!("../testdata/issei-2.1-launch-import-fail.jsonl");
const NO_VENV_WARN: &str = include_str!("../testdata/issei-2.1-preflight-no-venv.jsonl");
const FORCED_21: &str = include_str!("../testdata/issei-2.1-launch-forced.jsonl");
const BAD_VENV: &str = include_str!("../testdata/issei-2.1-preflight-bad-venv.jsonl");
const UNKNOWN_LEVEL: &str = include_str!("../testdata/issei-2.1-preflight-unknown-level.jsonl");
const PREFLIGHT_FAILED: &str = include_str!("../testdata/issei-launch-error.txt");
/// Issei 2.2.0's token and settings answers, written from the shapes it
/// documents (not measured).
const TOKEN_JSON: &str = include_str!("../testdata/issei-2.2-token.json");
const TOKEN_REFRESH: &str = include_str!("../testdata/issei-2.2-token-refresh.json");
const TOKEN_SET: &str = include_str!("../testdata/issei-2.2-token-set.json");
const TOKEN_CLEAR: &str = include_str!("../testdata/issei-2.2-token-clear.json");
const TOKEN_TEST: &str = include_str!("../testdata/issei-2.2-token-test.json");
const TOKEN_TEST_FAIL: &str = include_str!("../testdata/issei-2.2-token-test-fail.json");
const NO_ENDPOINT: &str = include_str!("../testdata/issei-2.2-token-no-endpoint-stderr.txt");
const SETTINGS_GET: &str = include_str!("../testdata/issei-2.2-settings-get.json");
const SETTINGS_SET: &str = include_str!("../testdata/issei-2.2-settings-set.json");
const BAD_AUTH: &str = include_str!("../testdata/issei-2.2-settings-bad-auth-stderr.txt");
/// Issei 3.1.0's `story find` as shipped (tag v3.1.0, 68c1f2b): spec
/// fixtures, not a live read (3.1.0 is not installed here).
const STORY_FIND: &str = include_str!("../testdata/issei-3.1-spec-story-find.json");
const STORY_FIND_ALL: &str = include_str!("../testdata/issei-3.1-spec-story-find-all.json");
const FIND_NO_JIRA: &str = include_str!("../testdata/issei-3.1-spec-story-find-no-jira-stderr.txt");
const FIND_UNKNOWN: &str = include_str!("../testdata/issei-3.1-spec-story-find-unknown-stderr.txt");

/// Answers by the call's first words; records every call, what went to
/// stdin and a launch's environment. `old`: an Issei that knows none of
/// the 1.4.0 verbs (clap's usage error), `version` what it says it is. A launch streams the measured JSONL up to
/// `all_up` and the rest once it is stopped; `demo-web` is refused for
/// pre-flight warnings unless `--force`, a `qa` launch dies.
pub struct Fake {
    pub calls: Mutex<Vec<Vec<String>>>,
    pub inputs: Mutex<Vec<(Vec<String>, String)>>,
    pub envs: Mutex<Vec<Vec<(String, String)>>>,
    pub old: bool,
    pub version: &'static str,
    /// `lint` answers clean.
    pub clean: std::sync::atomic::AtomicBool,
    /// What `restore --dry-run --json` answers (1.6.0 and later;
    /// `UNKNOWN_FLAG`: clap's usage error).
    pub dry: Mutex<&'static str>,
    /// The next `restore --json` answers 1.6.1's `no open run` (the run
    /// closed after the dry run).
    pub closed: AtomicBool,
    /// What `restore --json` answers: JSON, exit 1 when its `errors` are
    /// not empty (1.6.2); anything else is stderr, exit 1 (a store error).
    pub restored: Mutex<&'static str>,
    /// 1.8.0: `demo-api`'s own env policy, as `app set` left it.
    pub policy: Mutex<Option<String>>,
    /// Every verb but `--version` and `--help` fails with this on stderr,
    /// exit 1 (2.0.0's store this Mac cannot open, or another error).
    pub broken: Mutex<Option<&'static str>>,
    /// A launch without `--force` prints this stdout (JSONL) and stderr
    /// and exits 1 instead (Issei 2.0.7's refusals and warnings).
    pub scripted: Mutex<Option<(&'static str, &'static str)>>,
    /// A launch with `--force` prints this stdout (JSONL) and exits 0
    /// instead (Issei 2.1.0's run started past its warnings).
    pub forced: Mutex<Option<&'static str>>,
    /// `token --json` fails with this on stderr, exit 1 (2.2.0).
    pub token_fail: Mutex<Option<&'static str>>,
    /// `profile list --json`'s answer in place of `PROFILES`.
    pub profiles: Mutex<Option<&'static str>>,
    /// `list --json`'s answer in place of `LIST`.
    pub list: Mutex<Option<&'static str>>,
    /// 3.33.0: `story list --json`'s answer in place of `STORIES` (the
    /// keys `story add` added follow either way, as Issei lists them).
    pub stories: Mutex<Option<&'static str>>,
    /// The keys `story add` added (`story find` says they are stored).
    pub added: Mutex<Vec<String>>,
    /// `story find @me --json`: (0, stdout) or (exit, stderr) in place of
    /// `STORY_FIND`.
    pub mine: Mutex<Option<(i32, &'static str)>>,
    /// `story find @me` waits while this is set (5 s at most): a slow Jira.
    pub hold: AtomicBool,
    /// 3.47.0: `settings get <key> --json` answers from these (a key not
    /// here: Issei's usage error, exit 2); None: the verb is unknown, as
    /// before (`UNKNOWN_VERB`).
    pub settings: Mutex<Option<Vec<(String, String)>>>,
    /// 3.47.0: Issei 4.2.0's `debug attach-config <slug> --json`, by slug
    /// (0, stdout) or (exit, stderr); a slug not here: exit 1, no debug
    /// run up. None: an Issei without the verb (`UNKNOWN_VERB`).
    pub attach: Mutex<Option<AttachAnswers>>,
}

/// `debug attach-config`'s answers by slug: (0, stdout) or (exit, stderr).
pub type AttachAnswers = Vec<(String, (i32, String))>;

/// `story list --json`: `base`, then a story per key added.
fn stories_with(base: &str, added: &[String]) -> String {
    let mut v: Vec<serde_json::Value> = serde_json::from_str(base).unwrap();
    for k in added {
        v.push(serde_json::json!({
            "key": k, "summary": format!("added {k}"), "state": "new",
            "status": null, "source": "jira", "url": null, "repos": [],
        }));
    }
    serde_json::Value::Array(v).to_string()
}

/// `story find --json`'s `json`, the keys added `stored`.
fn found_with(json: &str, added: &[String]) -> String {
    let mut v: Vec<serde_json::Value> = serde_json::from_str(json).unwrap();
    for i in &mut v {
        if i["key"]
            .as_str()
            .is_some_and(|k| added.iter().any(|a| a == k))
        {
            i["stored"] = true.into();
        }
    }
    serde_json::Value::Array(v).to_string()
}

/// 1.8.0's `list --json` with `demo-api`'s policy `own` (None: inherit).
fn list_18(own: Option<&str>) -> String {
    let mut v: serde_json::Value = serde_json::from_str(LIST_18).unwrap();
    let app = &mut v[0]["apps"][0];
    app["env_policy"] = own.map_or(serde_json::Value::Null, |p| p.into());
    app["env_policy_effective"] = own.unwrap_or("replace").into();
    v.to_string()
}

fn out(code: i32, text: &str) -> (Option<i32>, Result<Output, Failure>) {
    (
        Some(code),
        Ok(Output {
            text: text.to_string(),
            truncated: false,
            stderr: String::new(),
        }),
    )
}

fn fail(code: i32, stderr: &str) -> (Option<i32>, Result<Output, Failure>) {
    (Some(code), Err(Failure::Exit(stderr.to_string())))
}

/// `env show`'s fixture rows for `--app` / `--env`.
fn env_rows(json: &str, a: &[&str]) -> String {
    let flag = |f: &str| a.iter().position(|x| *x == f).and_then(|i| a.get(i + 1));
    let rows: Vec<serde_json::Value> = serde_json::from_str(json).unwrap();
    let kept: Vec<serde_json::Value> = rows
        .into_iter()
        .filter(|r| flag("--app").is_none_or(|v| r["app"] == **v))
        .filter(|r| flag("--env").is_none_or(|v| r["env"] == **v))
        .collect();
    serde_json::Value::Array(kept).to_string()
}

impl Runner for Fake {
    fn run_in(
        &self,
        args: &[String],
        input: Option<&[u8]>,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> (Option<i32>, Result<Output, Failure>) {
        if let Some(i) = input {
            self.inputs
                .lock()
                .unwrap()
                .push((args.to_vec(), String::from_utf8_lossy(i).into_owned()));
        }
        self.run(args, timeout, cancel)
    }

    fn run(
        &self,
        args: &[String],
        _timeout: Duration,
        _cancel: Option<&AtomicBool>,
    ) -> (Option<i32>, Result<Output, Failure>) {
        self.calls.lock().unwrap().push(args.to_vec());
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        if a == ["--version"] {
            return out(0, self.version);
        }
        if a.last() == Some(&"--help") {
            return out(0, HELP);
        }
        if self.old {
            return fail(2, UNKNOWN_VERB);
        }
        if let Some(e) = *self.broken.lock().unwrap() {
            return fail(1, e);
        }
        let policy = parse::version(self.version) >= Some(POLICY);
        let venv = parse::version(self.version) >= Some((2, 1, 0));
        let list = *self.list.lock().unwrap();
        match a.as_slice() {
            // A test's own list (3.25.0: the debug chooser's).
            ["list", "--json"] if list.is_some() => out(0, list.unwrap_or(LIST)),
            // 2.1.0: one Python project whose apps have a venv setting.
            ["list", "--json"] if venv => out(0, LIST_21),
            // 1.8.0: one project (`demo`) whose app has an env policy.
            ["list", "--json"] if policy => {
                out(0, &list_18(self.policy.lock().unwrap().as_deref()))
            }
            ["list", "--json"] => out(0, LIST),
            [
                "app",
                "set",
                "demo",
                "demo-api",
                "--env-policy",
                p,
                "--json",
            ] => {
                *self.policy.lock().unwrap() = (*p != "inherit").then(|| p.to_string());
                match *p {
                    "project-wins" => out(0, APP_SET),
                    "inherit" => out(0, APP_SET_INHERIT),
                    _ => out(
                        0,
                        &serde_json::json!({"project": "demo", "app": "demo-api",
                            "env_policy": p, "env_policy_effective": p})
                        .to_string(),
                    ),
                }
            }
            ["app", "set", slug, app, ..] => {
                fail(1, &format!("issei: no app `{app}` in `{slug}`\n"))
            }
            ["profile", "list", "--json"] => {
                out(0, self.profiles.lock().unwrap().unwrap_or(PROFILES))
            }
            ["story", "list", "--json"] => out(
                0,
                &stories_with(
                    self.stories.lock().unwrap().unwrap_or(STORIES),
                    &self.added.lock().unwrap(),
                ),
            ),
            ["story", "show", "DEMO-1", "--json"] => out(0, STORY),
            ["story", "show", k, ..] => fail(1, &format!("issei: no story `{k}`\n")),
            ["story", "prep", k] => out(0, &format!("{k}: demo-shop on feature/fake-branch\n")),
            // 3.26.0: Issei 3.1.0's `story find` (exit 3: no Jira; 1: an
            // unknown user) and `story add`.
            ["story", "find", "@nojira", ..] => fail(3, FIND_NO_JIRA),
            ["story", "find", "@nobody", ..] => fail(1, FIND_UNKNOWN),
            ["story", "find", "@quiet", ..] => out(0, "[]"),
            ["story", "find", _, "--all", "--json"] => out(0, STORY_FIND_ALL),
            // 3.33.0: Stories' own `find @me`, slow or failing as set.
            ["story", "find", "@me", "--json"] => {
                let t = Instant::now();
                while self.hold.load(Ordering::Relaxed) && t.elapsed() < Duration::from_secs(5) {
                    std::thread::sleep(Duration::from_millis(2));
                }
                let added = self.added.lock().unwrap().clone();
                match *self.mine.lock().unwrap() {
                    Some((0, json)) => out(0, &found_with(json, &added)),
                    Some((code, err)) => fail(code, err),
                    None => out(0, &found_with(STORY_FIND, &added)),
                }
            }
            ["story", "find", _, "--json"] => {
                out(0, &found_with(STORY_FIND, &self.added.lock().unwrap()))
            }
            ["story", "add", k] => {
                self.added.lock().unwrap().push(k.to_string());
                out(0, "")
            }
            ["lint", "--json"] if self.clean.load(Ordering::Relaxed) => {
                out(0, r#"{"findings": [], "errors": 0}"#)
            }
            // Exit 1 with the JSON still printed, as Issei does.
            ["lint", "--json"] => out(1, LINT),
            ["doctor", "--json"] => out(0, DOCTOR),
            ["env", "show", "demo-shop", rest @ ..] => {
                let json = if rest.contains(&"--reveal") {
                    ENV_REVEAL
                } else {
                    ENV_SHOW
                };
                out(0, &env_rows(json, &a))
            }
            ["env", "show", slug, ..] => fail(1, &format!("issei: no project `{slug}`\n")),
            ["env", "set", ..] if a.contains(&"--json") => out(0, ENV_SET),
            ["env", "unset", ..] if a.contains(&"--json") => out(0, ENV_UNSET),
            ["env", "set", slug, app, env, key, ..] => {
                let known = ENV_SHOW.contains(&format!("\"{key}\""));
                let secret = if a.contains(&"--secret") {
                    " (secret)"
                } else {
                    ""
                };
                let what = if known { "set" } else { "created" };
                out(0, &format!("{slug}/{app} {env} {key}: {what}{secret}\n"))
            }
            ["env", "unset", slug, app, env, keys @ ..] => {
                if keys.contains(&"NOT_THERE") {
                    fail(
                        1,
                        &format!("issei: {slug}/{app} {env} has no NOT_THERE; nothing removed\n"),
                    )
                } else {
                    out(
                        0,
                        &format!("{slug}/{app} {env}: removed {}\n", keys.join(", ")),
                    )
                }
            }
            // 2.2.0's token and settings.
            ["token", "--json"] => match *self.token_fail.lock().unwrap() {
                Some(e) => fail(1, e),
                None => out(0, TOKEN_JSON),
            },
            ["token", "--refresh", "--json"] => out(0, TOKEN_REFRESH),
            ["token", "set", "--jira" | "--client-secret", "-", "--json"] => out(0, TOKEN_SET),
            ["token", "set", ..] => fail(2, "error: unexpected argument found\n"),
            ["token", "clear", "--jira", "--json"] => out(0, TOKEN_CLEAR),
            ["token", "clear", _, "--json"] => out(
                0,
                r#"{"jira_token_cleared":false,"client_secret_cleared":false,"cached_dropped":true}"#,
            ),
            // Exit 1 still prints the object.
            ["token", "test", "BAD-1", "--json"] => out(1, TOKEN_TEST_FAIL),
            ["token", "test", ..] => out(0, TOKEN_TEST),
            ["settings", "get", "--json"] => out(0, SETTINGS_GET),
            // 3.47.0: one setting, as Issei prints it.
            ["settings", "get", key, "--json"] if self.settings.lock().unwrap().is_some() => {
                let set = self.settings.lock().unwrap().clone().unwrap_or_default();
                match set.iter().find(|(k, _)| k == key) {
                    Some((_, v)) => out(
                        0,
                        &serde_json::json!({"key": key, "label": key, "kind": "text",
                            "secret": false, "value": v})
                        .to_string(),
                    ),
                    None => fail(2, &format!("issei: no setting `{key}`; the keys are: …\n")),
                }
            }
            ["debug", "attach-config", slug, "--json"] if self.attach.lock().unwrap().is_some() => {
                let all = self.attach.lock().unwrap().clone().unwrap_or_default();
                match all.iter().find(|(s, _)| s == slug) {
                    Some((_, (0, json))) => out(0, json),
                    Some((_, (code, err))) => fail(*code, err),
                    None => fail(
                        1,
                        &format!(
                            "issei: no debug run of `{slug}` is up: start one (issei launch {slug} --mode debug, or b in the TUI), then ask again\n"
                        ),
                    ),
                }
            }
            ["settings", "set", "jira-auth", v, "--json"] if !["basic", "bearer"].contains(v) => {
                fail(1, BAD_AUTH)
            }
            ["settings", "set", _, _, "--json"] => out(0, SETTINGS_SET),
            ["restore"] => out(0, "nothing to restore\n"),
            // 1.5.0 has no `--dry-run`: clap's usage error.
            ["restore", ..] if parse::version(self.version) < Some(OWNER_AWARE) => {
                fail(2, UNKNOWN_FLAG)
            }
            ["restore", "--dry-run", "--json", ..] => {
                let d = *self.dry.lock().unwrap();
                if d == UNKNOWN_FLAG {
                    fail(2, d)
                } else {
                    out(0, d)
                }
            }
            ["restore", ..] if a.contains(&"--json") => {
                let r = *self.restored.lock().unwrap();
                if self.closed.swap(false, Ordering::Relaxed) {
                    fail(1, RESTORE_NO_RUN)
                } else if !r.starts_with('{') {
                    fail(1, r)
                } else if parse::restore_plan(r).is_ok_and(|p| !p.errors.is_empty()) {
                    out(1, r)
                } else {
                    out(0, r)
                }
            }
            _ => fail(2, UNKNOWN_VERB),
        }
    }

    fn stream_term(
        &self,
        args: &[String],
        env: &[(String, String)],
        stop: &AtomicBool,
        on_pid: &mut dyn FnMut(u32),
        sink: &mut dyn FnMut(Pipe, &[u8]),
    ) -> (Option<i32>, Result<(), Failure>) {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        if a.first() != Some(&"launch") {
            // As the real one: a non-zero exit is `Failure::Exit`, its
            // stdout handed over all the same.
            return match self.stream(args, None, Duration::from_secs(5), Some(stop), sink) {
                (Some(c), Ok(())) if c != 0 => (Some(c), Err(Failure::Exit(String::new()))),
                other => other,
            };
        }
        self.calls.lock().unwrap().push(args.to_vec());
        self.envs.lock().unwrap().push(env.to_vec());
        if self.old {
            sink(Pipe::Err, UNKNOWN_VERB.as_bytes());
            return (Some(2), Err(Failure::Exit(String::new())));
        }
        if let Some(e) = *self.broken.lock().unwrap() {
            sink(Pipe::Err, e.as_bytes());
            return (Some(1), Err(Failure::Exit(String::new())));
        }
        // No real pid: 0 is never put in the live table.
        on_pid(0);
        let lines = |t: &str, sink: &mut dyn FnMut(Pipe, &[u8])| {
            for l in t.lines() {
                sink(Pipe::Out, format!("{l}\n").as_bytes());
            }
        };
        // A scripted refusal: an error's refuses with `--force` too (3.49.0:
        // Pluck always passes it); a warning's has its `forced` run.
        let forced = a.contains(&"--force") && self.forced.lock().unwrap().is_some();
        if !forced && let Some((out, err)) = *self.scripted.lock().unwrap() {
            lines(out, sink);
            sink(Pipe::Err, err.as_bytes());
            return (Some(1), Err(Failure::Exit(String::new())));
        }
        if a.contains(&"--force")
            && let Some(out) = *self.forced.lock().unwrap()
        {
            lines(out, sink);
            return (Some(0), Ok(()));
        }
        if a.contains(&"demo-web") && !a.contains(&"--force") {
            lines(LAUNCH_WARN, sink);
            sink(Pipe::Err, LAUNCH_WARN_ERR.as_bytes());
            return (Some(1), Err(Failure::Exit(String::new())));
        }
        if a.contains(&"qa") {
            lines(LAUNCH_FAIL, sink);
            return (Some(1), Err(Failure::Exit(String::new())));
        }
        let (up, rest) = LAUNCH.split_at(LAUNCH.find("{\"signal\"").unwrap());
        lines(up, sink);
        let t = Instant::now();
        while !stop.load(Ordering::Relaxed) && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        lines(rest, sink);
        (Some(0), Ok(()))
    }
}

/// `old`: Issei 1.3.2; `version`: what `--version` says.
pub fn fake_issei(old: bool) -> (IsseiSource, Arc<Fake>) {
    fake_with(
        old,
        if old {
            "issei 1.3.2\n"
        } else {
            "issei 1.5.0\n"
        },
    )
}

pub fn fake_with(old: bool, version: &'static str) -> (IsseiSource, Arc<Fake>) {
    let f = Arc::new(Fake {
        calls: Mutex::new(Vec::new()),
        inputs: Mutex::new(Vec::new()),
        envs: Mutex::new(Vec::new()),
        old,
        version,
        clean: AtomicBool::new(false),
        dry: Mutex::new(RESTORE_DRY),
        closed: AtomicBool::new(false),
        restored: Mutex::new(RESTORE_RUN),
        policy: Mutex::new(None),
        broken: Mutex::new(None),
        scripted: Mutex::new(None),
        forced: Mutex::new(None),
        token_fail: Mutex::new(None),
        profiles: Mutex::new(None),
        list: Mutex::new(None),
        stories: Mutex::new(None),
        added: Mutex::new(Vec::new()),
        mine: Mutex::new(None),
        hold: AtomicBool::new(false),
        settings: Mutex::new(None),
        attach: Mutex::new(None),
    });
    let mut k = IsseiSource::with_runner(f.clone(), PathBuf::from("/x/issei"));
    k.home = Some(PathBuf::from("/Users/me"));
    (k, f)
}

pub fn fake() -> (IsseiSource, Arc<Fake>) {
    fake_issei(false)
}

pub fn waker() -> Waker {
    Arc::new(|| {})
}

/// Visit `path` until `done` holds (2 s at most).
pub fn settle(k: &mut IsseiSource, path: &[usize], done: impl Fn(&IsseiSource) -> bool) {
    let w = waker();
    let t = Instant::now();
    loop {
        k.visit(path, "", &w);
        if done(k) || t.elapsed() > Duration::from_secs(2) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn loading(k: &IsseiSource, path: &[usize]) -> bool {
    k.rows_at(path, 0, "")
        .iter()
        .any(|r| matches!(r, Row::Node { hint, dim: true, .. } if hint == "loading…"))
}

/// The rows at `path`, once loaded.
fn level(k: &mut IsseiSource, path: &[usize]) -> Vec<Row> {
    settle(k, path, |k| !loading(k, path));
    k.rows_at(path, 0, "")
}

fn texts(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .map(|r| match r {
            Row::Node {
                text, hint, dim, ..
            } => {
                if *dim {
                    format!("({hint})")
                } else {
                    text.clone()
                }
            }
            _ => panic!("issei rows are nodes"),
        })
        .collect()
}

fn hint_of(r: &Row) -> String {
    match r {
        Row::Node { hint, .. } => hint.clone(),
        _ => String::new(),
    }
}

fn tag_of(r: &Row) -> String {
    match r {
        Row::Node { tag, .. } => tag.clone(),
        _ => String::new(),
    }
}

fn id_of(r: &Row) -> u64 {
    match r {
        Row::Node { id, .. } => *id,
        _ => panic!("a node"),
    }
}

fn calls(f: &Fake) -> Vec<Vec<String>> {
    f.calls.lock().unwrap().clone()
}

fn called(f: &Fake, want: &[&str]) -> bool {
    calls(f).iter().any(|c| c == want)
}

fn status_soon(k: &mut IsseiSource) -> Option<String> {
    let t = Instant::now();
    loop {
        if let Some(s) = k.take_status() {
            return Some(s);
        }
        if t.elapsed() > Duration::from_secs(3) {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The text of `id`'s detail once loaded.
fn detail_text(k: &mut IsseiSource, id: u64) -> String {
    k.open_detail(id, &waker());
    let t = Instant::now();
    loop {
        k.receive();
        match k.detail(id).map(|d| d.body) {
            Some(Body::Text { text, .. }) => return text,
            Some(Body::Failed(e)) => return format!("failed: {e}"),
            Some(Body::Rich { spans, .. }) => {
                return spans.iter().map(|s| s.text.as_str()).collect();
            }
            _ if t.elapsed() > Duration::from_secs(2) => return "timed out".into(),
            _ => std::thread::sleep(Duration::from_millis(5)),
        }
    }
}

/// Env › demo-shop › `env` › demo-api, loaded.
fn env_keys(k: &mut IsseiSource, env: usize) -> Vec<usize> {
    level(k, &[1]);
    let p = vec![1, 0, env, 0];
    level(k, &[1, 0]);
    level(k, &p);
    p
}

#[test]
fn the_top_level_names_each_part_of_issei() {
    let (k, _) = fake();
    assert_eq!(
        texts(&k.rows_at(&[], 0, "")),
        [
            "All projects",
            "Env",
            "Run",
            "Stories",
            "Lint",
            "Doctor",
            "Token",
            "Help",
            "Open project runner"
        ]
    );
    assert_eq!(k.rows_at(&[], 0, "").len(), TOP_ROWS);
    assert_eq!(k.crumbs(&[]), ["Projects"]);
}

#[test]
fn projects_list_their_apps_and_an_app_shows_its_details() {
    let (mut k, f) = fake();
    let rows = level(&mut k, &[0]);
    assert_eq!(texts(&rows), ["demo-shop", "demo-web", "Help"]);
    assert_eq!(hint_of(&rows[0]), "1 app · ~/src/demo-shop");
    assert_eq!(tag_of(&rows[0]), "1");
    assert!(called(&f, &["--version"]) && called(&f, &["list", "--json"]));
    assert!(
        k.keys(&rows[0])
            .contains(&"Ctrl+c copy the root".to_string())
    );
    let apps = level(&mut k, &[0, 0]);
    assert_eq!(texts(&apps), ["demo-api"]);
    assert_eq!(hint_of(&apps[0]), "node · service · 4517");
    assert_eq!(k.crumbs(&[0, 0]), ["Projects", "All projects", "demo-shop"]);
    let Action::Detail(id) = k.activate(&apps[0]) else {
        panic!("Enter shows the app")
    };
    let t = detail_text(&mut k, id);
    assert!(t.contains("run         npm run start"), "{t}");
    assert!(t.contains("dir         ~/src/demo-shop/api"));
    // The root's search finds an app.
    let hits = k.rows(0, "api");
    assert_eq!(texts(&hits), ["demo-api"]);
    assert_eq!(tag_of(&hits[0]), "All projects › demo-shop");
}

#[test]
fn a_projects_keys_are_masked_revealed_with_ctrl_e_and_masked_again() {
    let (mut k, f) = fake();
    let p = env_keys(&mut k, 0);
    assert_eq!(
        k.crumbs(&p),
        ["Projects", "Env", "demo-shop", "local", "demo-api"]
    );
    let keys = k.rows_at(&p, 0, "");
    assert_eq!(
        texts(&keys),
        ["PORT", "GREETING", "API_TOKEN", "ORIGINAL_ENV"]
    );
    assert_eq!(
        keys.iter().map(hint_of).collect::<Vec<_>>(),
        ["4517", "hello", "••••••••", "keep-me"]
    );
    assert!(called(&f, &["env", "show", "demo-shop", "--json"]));
    assert!(k.keys(&keys[2]).contains(&"Ctrl+e reveal".to_string()));
    // The env's tag counts the keys under it.
    assert_eq!(tag_of(&k.rows_at(&[1, 0], 0, "")[0]), "4");
    assert_eq!(
        k.toggle_env_reveal(&p, &waker()).as_deref(),
        Some("revealing…")
    );
    settle(&mut k, &p, |k| k.env.shows_secrets("demo-shop"));
    let token = |k: &IsseiSource| hint_of(&k.rows_at(&p, 0, "")[2]);
    assert_eq!(token(&k), "fake-token-not-real-0000");
    assert!(called(
        &f,
        &["env", "show", "demo-shop", "--reveal", "--json"]
    ));
    assert!(
        k.keys(&k.rows_at(&p, 0, "")[2])
            .contains(&"Ctrl+e hide".to_string())
    );
    // Leaving the project masks it and drops the real values.
    settle(&mut k, &[1], |_| true);
    assert!(k.env.revealing().is_none());
    assert!(
        k.env
            .get("demo-shop")
            .unwrap()
            .entries
            .iter()
            .all(|e| !e.value.contains("fake-"))
    );
    level(&mut k, &p);
    assert_eq!(token(&k), "••••••••");
    // Hiding the panel does too.
    k.toggle_env_reveal(&p, &waker());
    settle(&mut k, &p, |k| k.env.shows_secrets("demo-shop"));
    k.on_hide();
    assert!(!k.env.shows_secrets("demo-shop"));
    // Outside a project's keys Ctrl+e is nothing.
    assert_eq!(k.toggle_env_reveal(&[1], &waker()), None);
}

#[test]
fn an_app_with_no_keys_in_an_env_offers_ctrl_n() {
    let (mut k, _) = fake();
    let p = env_keys(&mut k, 3);
    assert_eq!(k.crumbs(&p)[3], "prod");
    let rows = k.rows_at(&p, 0, "");
    assert!(!texts(&rows).is_empty());
    // A level of an app is where Ctrl+n adds one.
    assert!(k.begin_new(&p, None));
    assert_eq!(
        k.edit_hint(true).as_deref(),
        Some("Name the new key of demo-api (demo-shop prod), then Enter")
    );
    k.cancel_edit();
    // In an env, the highlighted app.
    let apps = k.rows_at(&[1, 0, 3], 0, "");
    assert!(k.begin_new(&[1, 0, 3], Some(id_of(&apps[0]))));
    assert!(!k.begin_new(&[1], None), "not a level of keys");
}

#[test]
fn a_key_is_edited_with_its_real_value_and_saved_over_stdin() {
    let (mut k, f) = fake();
    let p = env_keys(&mut k, 0);
    let token = k.rows_at(&p, 0, "").remove(2);
    let Action::Issei(Op::EditKey(n)) = k.activate(&token) else {
        panic!("Enter edits")
    };
    assert_eq!(
        k.begin_edit(n, &waker()).as_deref(),
        Some("fetching API_TOKEN…")
    );
    let t = Instant::now();
    let got = loop {
        if let Some(v) = k.take_edit_value() {
            break v;
        }
        assert!(t.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(got.as_deref(), Ok("fake-token-not-real-0000"));
    assert!(called(
        &f,
        &[
            "env",
            "show",
            "demo-shop",
            "--app",
            "demo-api",
            "--env",
            "local",
            "--reveal",
            "--json"
        ]
    ));
    assert_eq!(k.edit_secret(), Some(true));
    assert_eq!(
        k.edit_hint(false).as_deref(),
        Some("Value of API_TOKEN (demo-shop demo-api local), then Enter")
    );
    let shows = |f: &Fake| {
        calls(f)
            .iter()
            .filter(|c| c.len() > 2 && c[..2] == ["env", "show"])
            .count()
    };
    let before = shows(&f);
    assert_eq!(
        k.save_edit("fake-new-value", &waker()).as_deref(),
        Some("saving API_TOKEN…")
    );
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("demo-shop/demo-api local API_TOKEN: set")
    );
    // The flag unchanged: none passed (it would set every env's).
    let inputs = f.inputs.lock().unwrap().clone();
    assert_eq!(
        inputs,
        [(
            ["env", "set", "demo-shop", "demo-api", "local", "API_TOKEN"]
                .map(String::from)
                .to_vec(),
            "fake-new-value".to_string()
        )]
    );
    assert!(calls(&f).iter().flatten().all(|a| a != "fake-new-value"));
    // The project lists again.
    settle(&mut k, &p, |_| shows(&f) > before);
    assert!(shows(&f) > before);
    // Ctrl+s turned it plain: `--plain`.
    let row = level(&mut k, &p).remove(2);
    let Action::Issei(Op::EditKey(n)) = k.activate(&row) else {
        panic!()
    };
    k.begin_edit(n, &waker());
    k.toggle_edit_secret();
    k.save_edit("v", &waker());
    status_soon(&mut k);
    let last = f.inputs.lock().unwrap().last().unwrap().0.clone();
    assert_eq!(last.last().map(String::as_str), Some("--plain"));
}

#[test]
fn ctrl_n_names_a_new_key_and_ctrl_backspace_deletes_on_a_second_press() {
    let (mut k, f) = fake();
    let p = env_keys(&mut k, 1);
    assert!(k.begin_new(&p, None));
    assert!(k.name_edit("2BAD").is_err());
    k.name_edit("NEW_KEY").unwrap();
    k.toggle_edit_secret();
    k.save_edit("fake-new", &waker());
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("demo-shop/demo-api dev NEW_KEY: created (secret)")
    );
    let (args, input) = f.inputs.lock().unwrap()[0].clone();
    assert_eq!(
        args,
        [
            "env",
            "set",
            "demo-shop",
            "demo-api",
            "dev",
            "NEW_KEY",
            "--secret"
        ]
    );
    assert_eq!(input, "fake-new");
    // Not toggled: no flag (Issei flags a new key by its name). The
    // project lists again after a save first.
    level(&mut k, &p);
    assert!(k.begin_new(&p, None));
    k.name_edit("PLAIN_ONE").unwrap();
    k.save_edit("x", &waker());
    status_soon(&mut k);
    assert_eq!(f.inputs.lock().unwrap()[1].0.len(), 6);
    let gone = level(&mut k, &p).remove(1);
    assert_eq!(
        k.delete_key(id_of(&gone), &waker()).as_deref(),
        Some("Ctrl+Backspace again within 3 s to delete GREETING")
    );
    assert!(
        !calls(&f)
            .iter()
            .any(|c| c.len() > 2 && c[..2] == ["env", "unset"])
    );
    k.delete_key(id_of(&gone), &waker());
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("demo-shop/demo-api dev: removed GREETING")
    );
    assert!(called(
        &f,
        &["env", "unset", "demo-shop", "demo-api", "dev", "GREETING"]
    ));
}

#[test]
fn run_lists_a_row_per_profile_and_per_project_and_no_env_by_mode_rows() {
    let (mut k, _) = fake();
    let rows = level(&mut k, &[2]);
    assert_eq!(
        texts(&rows),
        [
            "shop-dev-debug",
            "shop-local",
            "demo-shop",
            "demo-web",
            "Restore after a crash",
            "Help",
            "Help: profiles"
        ]
    );
    assert_eq!(hint_of(&rows[0]), "(profile) · debug · 1 app");
    assert_eq!(hint_of(&rows[1]), "(profile) · run · 1 app");
    assert_eq!(hint_of(&rows[2]), "1 app");
    // The env is the row's tag: a project starts on local, a profile on
    // its own.
    assert_eq!(
        rows[..4].iter().map(tag_of).collect::<Vec<_>>(),
        ["dev", "local", "local", "local"]
    );
    // Leaves: no env × mode level under a project any more.
    for r in &rows[..4] {
        assert!(matches!(r, Row::Node { child: None, .. }), "{r:?}");
    }
    assert!(
        rows.iter()
            .all(|r| !texts(std::slice::from_ref(r))[0].contains(" · ")),
        "no `local · run` rows"
    );
    assert_eq!(
        k.keys(&rows[2]),
        [
            "Enter run",
            "Shift+Enter debug",
            "Ctrl+t test",
            "Left/Right env"
        ]
    );
    // The level's count: the four rows.
    assert_eq!(tag_of(&k.rows_at(&[], 0, "")[2]), "4");
}

/// Issei 3.0.0 makes a profile per app (`"default": true`): Run leaves it
/// out, the app's project row launches it already.
#[test]
fn run_leaves_out_the_profiles_issei_made_for_each_app() {
    let (mut k, f) = fake();
    *f.profiles.lock().unwrap() = Some(include_str!(
        "../testdata/issei-3.0-spec-profile-list-default.json"
    ));
    let rows = level(&mut k, &[2]);
    assert_eq!(
        texts(&rows)[..4],
        ["shop-dev-debug", "shop-local", "demo-shop", "demo-web"]
    );
    assert!(!texts(&rows).contains(&"demo-api".to_string()));
}

/// The Run row named `name` (a project's, a profile's), loaded.
fn run_row(k: &mut IsseiSource, name: &str) -> Row {
    let rows = level(k, &[2]);
    row_named(&rows, name).clone()
}

/// demo-shop's Run row.
fn shop(k: &mut IsseiSource) -> Row {
    run_row(k, "demo-shop")
}

/// The launch node demo-shop's row makes now (in its env; `test`).
fn shop_launch(k: &mut IsseiSource, test: bool) -> usize {
    let r = shop(k);
    let item = k.launch_item(node_of_row(&r), test).unwrap();
    k.launch_node(item)
}

/// The picker level of demo-shop's launch, set up directly (3.49.0: Enter
/// on a Run row no longer opens it; the level is Branch's and Open
/// project runner's too, so its launch arm is still tested); the
/// launch's node.
fn pick_shop(k: &mut IsseiSource, row: &Row) -> usize {
    assert!(matches!(
        k.activate(row),
        Action::Issei(Op::Launch { test: false, .. })
    ));
    let n = shop_launch(k, false);
    k.set_picker(n);
    n
}

/// Right on `name`'s Run row until its env is `env`.
fn set_env(k: &mut IsseiSource, name: &str, env: &str) {
    for _ in 0..4 {
        let r = run_row(k, name);
        if tag_of(&r).split(" · ").next() == Some(env) {
            return;
        }
        k.cycle_env(id_of(&r), false);
    }
    panic!("no env {env}");
}

#[test]
fn left_and_right_cycle_the_env_on_the_row_and_it_is_kept() {
    let (mut k, f) = fake();
    let r = shop(&mut k);
    let id = id_of(&r);
    let before = calls(&f).len();
    assert_eq!(k.cycle_env(id, false).as_deref(), Some("demo-shop: dev"));
    assert_eq!(k.cycle_env(id, false).as_deref(), Some("demo-shop: qa"));
    assert_eq!(
        k.cycle_env(id, false).as_deref(),
        Some("demo-shop: prod (Enter asks twice)")
    );
    assert_eq!(k.cycle_env(id, false).as_deref(), Some("demo-shop: local"));
    assert_eq!(
        k.cycle_env(id, true).as_deref(),
        Some("demo-shop: prod (Enter asks twice)")
    );
    assert_eq!(k.cycle_env(id, true).as_deref(), Some("demo-shop: qa"));
    assert_eq!(calls(&f).len(), before, "no process per key");
    assert_eq!(tag_of(&shop(&mut k)), "qa");
    // Only a Run row has an env.
    let restore = id_of(&run_row(&mut k, "Restore after a crash"));
    assert_eq!(k.cycle_env(restore, false), None);
    assert!(!k.is_run_row(restore) && k.is_run_row(id));
    // What config `run_envs` keeps, by the row's key; a source made again
    // from it (the panel at its next start) has it on the row.
    assert_eq!(
        k.envs,
        BTreeMap::from([("issei:demo-shop".to_string(), "qa".to_string())])
    );
    let mut cfg = crate::config::Config::default();
    cfg.run_envs.clone_from(&k.envs);
    let json = serde_json::to_string(&cfg).unwrap();
    let back: crate::config::Config = serde_json::from_str(&json).unwrap();
    let (mut again, _) = fake();
    again.set_envs(&back.run_envs);
    assert_eq!(tag_of(&shop(&mut again)), "qa");
    assert_eq!(tag_of(&run_row(&mut again, "demo-web")), "local");
    // A profile starts on its own env and launches with `--env` only off
    // it.
    let p = run_row(&mut again, "shop-dev-debug");
    assert_eq!(tag_of(&p), "dev");
    let n = node_of_row(&p);
    let own = again.launch_item(n, false).unwrap();
    assert_eq!(
        again.launch_args(&own).unwrap(),
        ["launch", "--profile", "shop-dev-debug"]
    );
    again.cycle_env(id_of(&p), false);
    let qa = again.launch_item(n, false).unwrap();
    assert_eq!(
        again.launch_args(&qa).unwrap(),
        ["launch", "--profile", "shop-dev-debug", "--env", "qa"]
    );
    let test = again.launch_item(n, true).unwrap();
    assert_eq!(
        again.launch_args(&test).unwrap(),
        [
            "launch",
            "--profile",
            "shop-dev-debug",
            "--env",
            "qa",
            "--mode",
            "test"
        ]
    );
}

#[test]
fn enter_runs_ctrl_t_tests_and_shift_enter_runs_nothing_yet() {
    let (mut k, f) = fake();
    let r = shop(&mut k);
    let id = start(&mut k, &r).expect("a run view");
    k.stop(id, &waker());
    status_soon(&mut k);
    // 3.23's `local · run` row's argv, exactly.
    assert!(called(
        &f,
        &[
            "launch",
            "demo-shop",
            "--env",
            "local",
            "--mode",
            "run",
            "--force",
            "--json"
        ]
    ));
    let Some(Op::Launch { row, test: true }) = k.test_op(id_of(&r)) else {
        panic!("Ctrl+t tests")
    };
    let RowLaunch::Show(tid) = k.launch_row(row, true, &waker()) else {
        panic!("no Ply: here")
    };
    assert_ne!(tid, id, "a run of its own");
    k.stop(tid, &waker());
    status_soon(&mut k);
    assert!(called(
        &f,
        &[
            "launch",
            "demo-shop",
            "--env",
            "local",
            "--mode",
            "test",
            "--force",
            "--json"
        ]
    ));
    assert!(tag_of(&shop(&mut k)).starts_with("local · test: "));
    // Shift+Enter: the row's debug (3.25.0); not on Help.
    assert_eq!(
        k.debug_op(id_of(&r)),
        Some(Op::Debug {
            row: node_of_row(&r)
        })
    );
    let help = id_of(&run_row(&mut k, "Help"));
    assert_eq!(k.debug_op(help), None);
    assert_eq!(k.test_op(help), None);
}

/// Start the run of `row` (Enter) and return its view's id.
fn start(k: &mut IsseiSource, row: &Row) -> Option<u64> {
    match k.activate(row) {
        Action::Issei(Op::Run(n)) => k.start_run(n, false, &waker()),
        // A Run row (3.24.0), with no Ply: here.
        Action::Issei(Op::Launch { row, test }) => match k.launch_row(row, test, &waker()) {
            RowLaunch::Show(id) => Some(id),
            RowLaunch::Wait => None,
            RowLaunch::InPly => panic!("no Ply: it runs here"),
        },
        other => panic!("Enter runs it: {other:?}"),
    }
}

fn view_text(k: &IsseiSource, id: u64) -> String {
    match k.detail(id).map(|d| d.body) {
        Some(Body::Rich { spans, .. }) => spans.iter().map(|s| s.text.as_str()).collect(),
        _ => String::new(),
    }
}

#[test]
fn a_launch_streams_into_its_view_and_ctrl_k_stops_it_with_sigterm() {
    let (mut k, f) = fake();
    let launches = [shop(&mut k)];
    let id = start(&mut k, &launches[0]).expect("a run view");
    assert!(k.running(id));
    let t = Instant::now();
    while !view_text(&k, id).contains("all up") && t.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let v = view_text(&k, id);
    // No Ply here: the view says what Ply 2.7.0 would do, then the run.
    assert!(
        v.starts_with(&format!("{}\nstarting  demo-api:4517\n", crate::ply::OLDER)),
        "{v}"
    );
    assert!(v.contains("demo-api | demo api listening on 127.0.0.1:4517\n"));
    assert!(v.contains("demo-api  up\n"));
    let row = |k: &mut IsseiSource| shop(k);
    assert_eq!(tag_of(&row(&mut k)), "local · running 0 s · 1 up");
    let r = row(&mut k);
    assert_eq!(k.keys(&r)[0], "Enter show it");
    assert_eq!(k.detail_keys(id), ["Ctrl+k stop"]);
    // Enter again shows the same run.
    let r = row(&mut k);
    assert_eq!(start(&mut k, &r), Some(id));
    assert_eq!(
        k.stop(id, &waker()).as_deref(),
        Some("stopping… (SIGTERM sent)")
    );
    assert!(view_text(&k, id).contains("stopping… SIGTERM sent"));
    assert!(
        k.stop(id, &waker())
            .unwrap()
            .contains("Pluck sends nothing more"),
        "a second Ctrl+k sends nothing"
    );
    let status = status_soon(&mut k);
    assert_eq!(
        status.as_deref(),
        Some("issei launch demo-shop --env local --mode run: torn down · 1 file restored")
    );
    assert!(!k.running(id));
    assert!(view_text(&k, id).ends_with("torn down · 1 file restored\n"));
    assert_eq!(tag_of(&row(&mut k)), "local · stopped");
    match k.detail(id).map(|d| d.body) {
        Some(Body::Rich {
            run: Some(RunState::Done(e)),
            ..
        }) => assert!(e.starts_with("stopped · "), "{e}"),
        other => panic!("{other:?}"),
    }
    // The launch got a PATH (launchd's alone has no npm).
    let env = f.envs.lock().unwrap()[0].clone();
    assert_eq!(env[0].0, "PATH");
    assert!(!env[0].1.is_empty());
    assert!(called(
        &f,
        &[
            "launch",
            "demo-shop",
            "--env",
            "local",
            "--mode",
            "run",
            "--force",
            "--json"
        ]
    ));
    let r = row(&mut k);
    assert_eq!(
        k.ctrl_o(id_of(&r)),
        Some(Op::LastRun((id & !RUN_ID) as usize))
    );
}

/// 3.49.0, the user's "issie should not try to police that. that is on
/// the app": a launch from Pluck always carries `--force`, so an Issei
/// with pre-flight warnings (one before 6.1.0; demo-web's fake refuses
/// without the flag) starts it on the first Enter. Nothing asks, no
/// Ctrl+Enter is offered, one launch call.
#[test]
fn pre_flight_warnings_never_stop_a_launch_from_pluck() {
    let (mut k, f) = fake();
    let web = [run_row(&mut k, "demo-web")];
    let id = start(&mut k, &web[0]).unwrap();
    let t = Instant::now();
    while !view_text(&k, id).contains("all up") && t.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let v = view_text(&k, id);
    assert!(v.contains("all up"), "{v}");
    assert!(!v.contains("Ctrl+Enter"), "{v}");
    let launches: Vec<Vec<String>> = calls(&f).into_iter().filter(|c| c[0] == "launch").collect();
    assert_eq!(
        launches,
        [[
            "launch", "demo-web", "--env", "local", "--mode", "run", "--force", "--json"
        ]
        .map(String::from)
        .to_vec()]
    );
    assert_eq!(k.ctrl_enter(id), None);
    let row = run_row(&mut k, "demo-web");
    assert!(
        !k.keys(&row).iter().any(|x| x.contains("force")),
        "{:?}",
        k.keys(&row)
    );
    k.stop(id, &waker());
    status_soon(&mut k);
}

#[test]
fn a_dying_app_fails_the_launch_and_a_prod_launch_asks_twice() {
    let (mut k, f) = fake();
    set_env(&mut k, "demo-shop", "qa");
    let qa = shop(&mut k);
    assert_eq!(tag_of(&qa), "qa");
    let id = start(&mut k, &qa).unwrap();
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("issei launch demo-shop --env qa --mode run: fail demo-api: service exited (code 3)")
    );
    assert!(view_text(&k, id).contains("tearing down: service exited (demo-api)"));
    assert_eq!(tag_of(&shop(&mut k)), "qa · failed");
    // Another env: the row says its env, and the last run's end only in
    // that env.
    set_env(&mut k, "demo-shop", "prod");
    let prod = shop(&mut k);
    assert_eq!(tag_of(&prod), "prod");
    // Prod: the first Enter only arms it.
    assert_eq!(start(&mut k, &prod), None);
    assert_eq!(k.take_status().as_deref(), Some(PROD_AGAIN));
    let prod_run = [
        "launch",
        "demo-shop",
        "--env",
        "prod",
        "--mode",
        "run",
        "--force",
        "--json",
    ];
    assert!(!called(&f, &prod_run));
    // Esc cancels it: the next Enter asks again, nothing ran.
    assert!(k.cancel_prod());
    assert_eq!(
        k.take_status().as_deref(),
        Some("prod: cancelled, nothing ran")
    );
    assert!(!k.cancel_prod(), "nothing waits: Esc goes back");
    assert_eq!(start(&mut k, &prod), None);
    assert_eq!(k.take_status().as_deref(), Some(PROD_AGAIN));
    assert!(!called(&f, &prod_run));
    // The second Enter runs it, once (not asked a third time).
    let id = start(&mut k, &prod).expect("the second press launches");
    k.stop(id, &waker());
    status_soon(&mut k);
    assert!(called(&f, &prod_run));
}

#[test]
fn a_profile_launches_with_its_name() {
    let (mut k, f) = fake();
    let rows = level(&mut k, &[2]);
    let id = start(&mut k, &rows[1]).unwrap();
    assert_eq!(
        k.detail(id).unwrap().title,
        "issei launch --profile shop-local"
    );
    k.stop(id, &waker());
    status_soon(&mut k);
    assert!(called(
        &f,
        &["launch", "--profile", "shop-local", "--force", "--json"]
    ));
}

#[test]
fn restore_runs_on_a_second_press_and_never_beside_a_launch_of_ours() {
    let (mut k, f) = fake();
    let rows = level(&mut k, &[2]);
    let restore = &rows[4];
    assert_eq!(k.keys(restore)[0], "Enter restore (twice)");
    assert_eq!(start(&mut k, restore), None);
    assert!(
        k.take_status()
            .unwrap()
            .starts_with("Enter again within 3 s")
    );
    assert!(!called(&f, &["restore"]));
    let id = start(&mut k, restore).unwrap();
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("issei restore: nothing to restore")
    );
    assert!(view_text(&k, id).contains("nothing to restore"));
    // While a launch of Pluck's runs, it is refused.
    let launches = [shop(&mut k)];
    let lid = start(&mut k, &launches[0]).unwrap();
    let rows = level(&mut k, &[2]);
    assert_eq!(start(&mut k, &rows[4]), None);
    assert_eq!(
        k.take_status().as_deref(),
        Some("a launch runs here: stop it first (Ctrl+k in its view)")
    );
    k.stop(lid, &waker());
    status_soon(&mut k);
}

/// Issei 1.6.1 (`restore --run`), its Restore level loaded.
fn restore_level_161(dry: &'static str) -> (IsseiSource, Arc<Fake>, Vec<Row>) {
    let (mut k, f) = fake_with(false, "issei 1.6.1\n");
    *f.dry.lock().unwrap() = dry;
    let run = level(&mut k, &[2]);
    assert_eq!(texts(&run)[4], "Restore after a crash");
    let rows = level(&mut k, &[2, 4]);
    (k, f, rows)
}

fn dry_runs(f: &Fake) -> usize {
    calls(f)
        .iter()
        .filter(|c| c[..] == ["restore", "--dry-run", "--json"])
        .count()
}

#[test]
fn restore_lists_the_open_runs_then_restores_those_by_id_on_a_second_press() {
    let (mut k, f, rows) = restore_level_161(RESTORE_DRY);
    assert_eq!(
        texts(&rows),
        ["run 1 · demo-web", "run 2 · demo-shop", "Restore 1 run"]
    );
    assert_eq!(
        hint_of(&rows[0]),
        "started 2026-11-05 02:27 · owner dead (pid 4569) · 1 file · 1 app (0 running)"
    );
    assert_eq!(
        hint_of(&rows[1]),
        "started 2026-11-05 02:27 · owner alive (pid 4646) · 1 file · 1 app (0 running)"
    );
    assert_eq!(
        rows.iter().map(tag_of).collect::<Vec<_>>(),
        ["restore", "skip", ""]
    );
    assert_eq!(
        hint_of(&rows[2]),
        "issei restore --run 1: stops their apps, puts their .env files back"
    );
    // The Run level's row counts the open runs.
    assert_eq!(tag_of(&k.rows_at(&[2], 0, "")[4]), "2");
    // Enter on a run: what it holds, with `~`.
    let Action::Detail(id) = k.activate(&rows[1]) else {
        panic!("Enter shows the run")
    };
    let t = detail_text(&mut k, id);
    assert!(t.starts_with("run 2 · demo-shop\n"), "{t}");
    assert!(t.contains("owner       owner alive (pid 4646)"), "{t}");
    assert!(t.contains("action      skip: its issei is still running it"));
    assert!(
        t.contains("files       ~/src/demo-shop/api/.env  ← ~/src/demo-shop/api/.env.issei.bak")
    );
    assert!(t.contains("apps        demo-api  npm pid 4663  not running"));
    // A second press restores exactly the run listed.
    assert_eq!(k.keys(&rows[2])[0], "Enter restore (twice)");
    assert_eq!(start(&mut k, &rows[2]), None);
    assert!(
        k.take_status()
            .unwrap()
            .starts_with("Enter again within 3 s: restores the runs listed")
    );
    assert!(!calls(&f).iter().any(|c| c.contains(&"--run".to_string())));
    let before = dry_runs(&f);
    let id = start(&mut k, &rows[2]).unwrap();
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("issei restore --run 1: restored 1 file(s), stopped 0 app(s)")
    );
    assert!(called(&f, &["restore", "--run", "1", "--json"]));
    assert_eq!(k.detail(id).unwrap().title, "issei restore --run 1");
    let v = view_text(&k, id);
    assert!(
        v.starts_with(
            "run 2 · demo-shop  restored: 1 file, 1 app\nrestored 1 file(s), stopped 0 app(s)\n"
        ),
        "{v}"
    );
    // The list is read again.
    level(&mut k, &[2, 4]);
    assert_eq!(dry_runs(&f), before + 1);
}

#[test]
fn a_run_that_closed_after_the_dry_run_is_no_failure() {
    let (mut k, f, rows) = restore_level_161(RESTORE_DRY);
    f.closed.store(true, Ordering::Relaxed);
    let before = dry_runs(&f);
    start(&mut k, &rows[2]);
    k.take_status();
    let id = start(&mut k, &rows[2]).unwrap();
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("issei restore --run 1: those runs had closed already; the list is read again")
    );
    match k.detail(id).map(|d| d.body) {
        Some(Body::Rich {
            run: Some(RunState::Done(e)),
            ..
        }) => assert_eq!(e, "closed meanwhile · nothing to do"),
        other => panic!("{other:?}"),
    }
    level(&mut k, &[2, 4]);
    assert_eq!(dry_runs(&f), before + 1, "the dry run once more");
}

#[test]
fn restore_lists_nothing_open_and_stays_refused_beside_a_launch_of_ours() {
    let (mut k, f, rows) = restore_level_161(RESTORE_NONE);
    assert_eq!(texts(&rows), ["(nothing to restore: no run was left open)"]);
    *f.dry.lock().unwrap() = RESTORE_DRY;
    k.reload(&[2, 4]);
    let rows = level(&mut k, &[2, 4]);
    let launches = [shop(&mut k)];
    let lid = start(&mut k, &launches[0]).unwrap();
    assert_eq!(start(&mut k, &rows[2]), None);
    assert_eq!(
        k.take_status().as_deref(),
        Some("a launch runs here: stop it first (Ctrl+k in its view)")
    );
    k.stop(lid, &waker());
    status_soon(&mut k);
}

#[test]
fn with_issei_1_6_0_restore_has_no_run_ids_and_warns_of_an_ownerless_run() {
    let (mut k, f) = fake_with(false, "issei 1.6.0\n");
    *f.dry.lock().unwrap() = RESTORE_DRY_OWNERLESS;
    level(&mut k, &[2]);
    let rows = level(&mut k, &[2, 4]);
    assert_eq!(
        texts(&rows),
        ["run 3 · demo-shop", "run 4 · demo-web", "Restore 1 run"]
    );
    assert!(hint_of(&rows[1]).contains("owner unknown"));
    assert_eq!(
        hint_of(&rows[2]),
        "issei restore: stops their apps, puts their .env files back · 1 with no owner \
         recorded: if it is a launch running now, it is stopped too"
    );
    start(&mut k, &rows[2]);
    k.take_status();
    start(&mut k, &rows[2]).unwrap();
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("issei restore: restored 1 file(s), stopped 0 app(s)")
    );
    assert!(called(&f, &["restore", "--json"]));
}

#[test]
fn before_1_6_0_restore_is_one_row_and_a_usage_error_says_what_it_needs() {
    // 1.5.0: the 3.12.0 row (Enter twice runs `issei restore`).
    let (mut old, f) = fake();
    let run = level(&mut old, &[2]);
    assert_eq!(old.keys(&run[4])[0], "Enter restore (twice)");
    assert_eq!(dry_runs(&f), 0);
    // One that says 1.6.0 but has no `--dry-run`.
    let (_, _, rows) = restore_level_161(UNKNOWN_FLAG);
    assert_eq!(
        texts(&rows),
        ["(needs a newer Issei (1.6.0 or later) to list what it would restore)"]
    );
}

#[test]
fn env_set_and_unset_read_issei_1_6s_json() {
    let (mut k, f) = fake_with(false, "issei 1.6.1\n");
    let p = env_keys(&mut k, 0);
    assert!(k.begin_new(&p, None));
    k.name_edit("BRAND_NEW_KEY").unwrap();
    k.save_edit("fake-x", &waker());
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("demo-shop/demo-api qa BRAND_NEW_KEY: set (secret)")
    );
    let args = f.inputs.lock().unwrap()[0].0.clone();
    assert_eq!(args.last().map(String::as_str), Some("--json"));
    let gone = level(&mut k, &p).remove(1);
    k.delete_key(id_of(&gone), &waker());
    k.delete_key(id_of(&gone), &waker());
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("demo-shop/demo-api dev: removed K1 K2")
    );
    assert!(called(
        &f,
        &[
            "env",
            "unset",
            "demo-shop",
            "demo-api",
            "local",
            "GREETING",
            "--json"
        ]
    ));
}

/// `RESTORE_DRY` with its live run turned into one with no owner.
fn dry_with_ownerless() -> &'static str {
    let mut v: serde_json::Value = serde_json::from_str(RESTORE_DRY).unwrap();
    v["runs"][1]["owner"] = serde_json::Value::Null;
    v["runs"][1]["action"] = "restore".into();
    v["skipped"] = 0.into();
    Box::leak(v.to_string().into_boxed_str())
}

#[test]
fn at_start_only_runs_whose_issei_is_gone_are_restored_by_id() {
    let (_, f) = fake_with(false, "issei 1.6.1\n");
    assert_eq!(
        restore::auto(&*f, &|| 0),
        restore::Auto::Restored {
            runs: 1,
            summary: "restored 1 file(s), stopped 0 app(s)".into(),
            errors: 0,
            lost: None,
            told: false,
            left: 0
        }
    );
    assert!(called(&f, &["restore", "--json", "--run", "1"]));
    // A run with no owner is never restored unasked.
    let (_, f) = fake_with(false, "issei 1.6.1\n");
    *f.dry.lock().unwrap() = RESTORE_DRY_OWNERLESS;
    assert_eq!(
        restore::auto(&*f, &|| 0),
        restore::Auto::Nothing { left: 1 }
    );
    assert_eq!(
        calls(&f).len(),
        2,
        "--version, the dry run: {:?}",
        calls(&f)
    );
    let (_, f) = fake_with(false, "issei 1.6.1\n");
    *f.dry.lock().unwrap() = dry_with_ownerless();
    assert!(matches!(
        restore::auto(&*f, &|| 0),
        restore::Auto::Restored {
            runs: 1,
            left: 1,
            ..
        }
    ));
    assert!(called(&f, &["restore", "--json", "--run", "1"]));
}

#[test]
fn at_start_issei_1_6_0_restores_only_when_every_run_crashed() {
    let (_, f) = fake_with(false, "issei 1.6.0\n");
    assert!(matches!(
        restore::auto(&*f, &|| 0),
        restore::Auto::Restored { runs: 1, .. }
    ));
    assert!(called(&f, &["restore", "--json"]));
    let (_, f) = fake_with(false, "issei 1.6.0\n");
    *f.dry.lock().unwrap() = dry_with_ownerless();
    assert_eq!(restore::auto(&*f, &|| 0), restore::Auto::Left { left: 2 });
    assert!(!called(&f, &["restore", "--json"]));
}

#[test]
fn at_start_nothing_runs_beside_a_launch_or_with_an_older_issei() {
    let (_, f) = fake_with(false, "issei 1.6.1\n");
    assert_eq!(restore::auto(&*f, &|| 1), restore::Auto::Busy);
    assert_eq!(dry_runs(&f), 0);
    let (_, f) = fake();
    assert_eq!(restore::auto(&*f, &|| 0), restore::Auto::Older);
    assert_eq!(calls(&f), [vec!["--version".to_string()]]);
}

#[test]
fn at_start_a_restore_with_errors_is_a_result_and_a_store_error_a_failure() {
    // 1.6.2: a lost backup is an error, exit 1, the JSON still printed.
    let (_, f) = fake_with(false, "issei 1.6.2\n");
    *f.restored.lock().unwrap() = RESTORE_LOST;
    assert_eq!(
        restore::auto(&*f, &|| 0),
        restore::Auto::Restored {
            runs: 1,
            summary: "no file put back, stopped 0 app(s)".into(),
            errors: 1,
            lost: None,
            told: false,
            left: 0
        }
    );
    // Exit 1 and no JSON: a store error.
    let (_, f) = fake_with(false, "issei 1.6.2\n");
    *f.restored.lock().unwrap() = "issei: database is locked\n";
    assert_eq!(restore::auto(&*f, &|| 0), restore::Auto::Failed);
}

#[test]
fn a_restore_with_errors_ends_as_a_result_and_its_level_says_what_to_fix() {
    let (mut k, f) = fake_with(false, "issei 1.6.2\n");
    level(&mut k, &[2]);
    let rows = level(&mut k, &[2, 4]);
    *f.restored.lock().unwrap() = RESTORE_LOST;
    start(&mut k, &rows[2]);
    k.take_status();
    let id = start(&mut k, &rows[2]).unwrap();
    // The next dry run lists only what is still wrong.
    *f.dry.lock().unwrap() = RESTORE_LOST_DRY;
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("issei restore --run 1: no file put back, stopped 0 app(s), 1 error")
    );
    let v = view_text(&k, id);
    assert_eq!(
        v.lines().take(3).collect::<Vec<_>>(),
        [
            "run 1 · demo-web  1 file could not be put back: still open",
            "no file put back, stopped 0 app(s), 1 error",
            "error  /Users/me/src/demo-web/api/.env: backup \
             /Users/me/src/demo-web/api/.env.issei.bak is gone and the file still holds what \
             issei wrote; the original is lost",
        ],
        "{v}"
    );
    match k.detail(id).map(|d| d.body) {
        Some(Body::Rich {
            run: Some(RunState::Done(e)),
            ..
        }) => assert!(e.starts_with("1 error · exit 1 · "), "{e}"),
        other => panic!("{other:?}"),
    }
    let rows = level(&mut k, &[2, 4]);
    assert_eq!(texts(&rows), ["run 1 · demo-web", "Restore 1 run"]);
    assert_eq!(
        hint_of(&rows[0]),
        "1 file could not be put back: fix it by hand, then restore again · started \
         2026-11-05 02:58 · owner dead (pid 83189) · 1 file · 0 apps (0 running)"
    );
    let Action::Detail(d) = k.activate(&rows[0]) else {
        panic!("Enter shows the run")
    };
    let t = detail_text(&mut k, d);
    assert!(
        t.contains(
            "error       ~/src/demo-web/api/.env: backup ~/src/demo-web/api/.env.issei.bak is \
             gone"
        ),
        "{t}"
    );
    assert!(
        t.contains("fix the file by hand, then restore again"),
        "{t}"
    );
    // Fixed by hand, the next restore closes the run: the rows say
    // nothing more.
    *f.restored.lock().unwrap() = RESTORE_RUN;
    start(&mut k, &rows[1]);
    k.take_status();
    start(&mut k, &rows[1]).unwrap();
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("issei restore --run 1: restored 1 file(s), stopped 0 app(s)")
    );
    let rows = level(&mut k, &[2, 4]);
    assert!(
        hint_of(&rows[0]).starts_with("started "),
        "{}",
        hint_of(&rows[0])
    );
}

#[test]
fn a_restore_that_exits_1_with_no_json_is_a_failure() {
    let (mut k, f) = fake_with(false, "issei 1.6.2\n");
    level(&mut k, &[2]);
    let rows = level(&mut k, &[2, 4]);
    *f.restored.lock().unwrap() = "issei: database is locked\n";
    start(&mut k, &rows[2]);
    k.take_status();
    let id = start(&mut k, &rows[2]).unwrap();
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("issei restore --run 1: database is locked")
    );
    match k.detail(id).map(|d| d.body) {
        Some(Body::Rich {
            run: Some(RunState::Done(e)),
            ..
        }) => assert!(e.starts_with("exit 1 · "), "{e}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_live_runs_apps_read_as_running_and_it_is_skipped() {
    // 1.6.2 reads `running` for a live run too, and an orphaned npm app.
    let (mut k, f) = fake_with(false, "issei 1.6.2\n");
    *f.dry.lock().unwrap() = RESTORE_DRY_LIVE;
    level(&mut k, &[2]);
    let rows = level(&mut k, &[2, 4]);
    assert_eq!(
        texts(&rows),
        ["run 2 · demo-pay", "run 3 · demo-shop", "Restore 1 run"]
    );
    assert_eq!(
        hint_of(&rows[0]),
        "started 2026-11-05 03:01 · owner dead (pid 89830) · 1 file · 1 app (1 running)"
    );
    assert_eq!(
        hint_of(&rows[1]),
        "started 2026-11-05 03:02 · owner alive (pid 90428) · 1 file · 1 app (1 running)"
    );
    assert_eq!(
        rows.iter().map(tag_of).collect::<Vec<_>>(),
        ["restore", "skip", ""]
    );
    assert_eq!(
        hint_of(&rows[2]),
        "issei restore --run 2: stops their apps, puts their .env files back"
    );
}

#[test]
fn with_issei_1_6_3_the_restore_level_flags_a_lost_file_before_any_restore() {
    let (mut k, f) = fake_with(false, "issei 1.6.3\n");
    *f.dry.lock().unwrap() = STATES_DRY;
    level(&mut k, &[2]);
    let rows = level(&mut k, &[2, 4]);
    assert_eq!(
        texts(&rows),
        [
            "run 1 · demo-shop",
            "run 2 · demo-web",
            "run 3 · demo-pay",
            "run 4 · demo-new",
            "Restore 4 runs"
        ]
    );
    // No restore ran: the dry run itself says the backup is gone.
    assert_eq!(
        hint_of(&rows[1]),
        "1 file LOST (backup gone): fix it by hand, then restore again · started 2026-11-05 \
         04:02 · owner dead (pid 26029) · 1 file · 1 app (0 running)"
    );
    assert!(hint_of(&rows[2]).contains("· 1 file (1 back already) ·"));
    assert!(
        hint_of(&rows[4])
            .ends_with(" · 1 file LOST (backup gone): left as it is, its run stays open"),
        "{}",
        hint_of(&rows[4])
    );
    let Action::Detail(d) = k.activate(&rows[1]) else {
        panic!("Enter shows the run")
    };
    let t = detail_text(&mut k, d);
    assert!(
        t.contains("files       ~/src/demo-web/api/.env  LOST\n"),
        "{t}"
    );
    // Restored: exit 1 for the lost file, a result; the run stays listed,
    // said LOST once.
    *f.restored.lock().unwrap() = STATES;
    start(&mut k, &rows[4]);
    k.take_status();
    let id = start(&mut k, &rows[4]).unwrap();
    *f.dry.lock().unwrap() = STATES_AFTER;
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some(
            "issei restore --run 1 --run 2 --run 3 --run 4: restored 2 file(s), 1 back \
             already, 1 not put back, stopped 0 app(s)"
        )
    );
    assert!(view_text(&k, id).contains("run 3 · demo-pay  closed: 1 file back already, 1 app\n"));
    let rows = level(&mut k, &[2, 4]);
    assert_eq!(texts(&rows), ["run 2 · demo-web", "Restore 1 run"]);
    assert!(hint_of(&rows[0]).starts_with("1 file LOST (backup gone): fix it by hand"));
    assert!(!hint_of(&rows[0]).contains("could not be put back"));
}

#[test]
fn with_issei_1_6_3_a_file_it_could_not_write_is_still_told_from_the_last_restore() {
    // A dir it cannot write: `lost` counts it, but the next dry run calls
    // the file `backup`; the restore's error says why it is listed again.
    let (mut k, f) = fake_with(false, "issei 1.6.3\n");
    *f.dry.lock().unwrap() = STATES_DRY;
    level(&mut k, &[2]);
    let rows = level(&mut k, &[2, 4]);
    *f.restored.lock().unwrap() = STATES_UNWRITABLE;
    start(&mut k, &rows[4]);
    k.take_status();
    start(&mut k, &rows[4]).unwrap();
    *f.dry.lock().unwrap() = STATES_UNWRITABLE_AFTER;
    assert!(
        status_soon(&mut k)
            .unwrap()
            .ends_with(": no file put back, 2 back already, 2 not put back, stopped 0 app(s)")
    );
    let rows = level(&mut k, &[2, 4]);
    assert_eq!(
        texts(&rows),
        ["run 1 · demo-shop", "run 2 · demo-web", "Restore 2 runs"]
    );
    assert!(hint_of(&rows[0]).starts_with("1 file could not be put back: fix it by hand"));
    assert!(hint_of(&rows[1]).starts_with("1 file LOST (backup gone): fix it by hand"));
    let Action::Detail(d) = k.activate(&rows[0]) else {
        panic!("Enter shows the run")
    };
    let t = detail_text(&mut k, d);
    assert!(t.contains("~/src/demo-shop/api/.env  backup\n"), "{t}");
    assert!(
        t.contains("error       ~/src/demo-shop/api/.env: Permission denied (os error 13)"),
        "{t}"
    );
}

#[test]
fn at_start_issei_1_6_3_restores_every_crashed_run_and_counts_a_lost_file() {
    // A run whose files are all back already is restored too (it closes);
    // the lost one is counted, never a failure.
    let (_, f) = fake_with(false, "issei 1.6.3\n");
    *f.dry.lock().unwrap() = STATES_DRY;
    *f.restored.lock().unwrap() = STATES;
    assert_eq!(
        restore::auto(&*f, &|| 0),
        restore::Auto::Restored {
            runs: 4,
            summary: "restored 2 file(s), 1 back already, 1 not put back, stopped 0 app(s)".into(),
            errors: 1,
            lost: Some(1),
            told: false,
            left: 0
        }
    );
    assert!(called(
        &f,
        &[
            "restore", "--json", "--run", "1", "--run", "2", "--run", "3", "--run", "4"
        ]
    ));
}

#[test]
fn at_start_issei_1_7_0_counts_each_outcome_and_notes_nothing() {
    let (_, f) = fake_with(false, "issei 1.7.0\n");
    *f.dry.lock().unwrap() = OUTCOME_DRY;
    *f.restored.lock().unwrap() = OUTCOME_RESTORE;
    let (got, noted) = restore::auto_noting(&*f, &|| 0);
    assert_eq!(
        got,
        restore::Auto::Restored {
            runs: 5,
            summary: "put back 1 file(s), deleted 1 (no original), 1 back already, 1 LOST \
                      (backup gone), 1 error, stopped 0 app(s)"
                .into(),
            errors: 2,
            lost: Some(1),
            told: true,
            left: 0
        }
    );
    // Its next dry run says why (`last_error`); 1.6.x's note is not kept.
    assert!(noted.is_empty(), "{noted:?}");
    // 1.6.3's restore of the same kind is still noted.
    let (_, f) = fake_with(false, "issei 1.6.3\n");
    *f.dry.lock().unwrap() = STATES_DRY;
    *f.restored.lock().unwrap() = STATES_UNWRITABLE;
    let (got, noted) = restore::auto_noting(&*f, &|| 0);
    assert!(matches!(got, restore::Auto::Restored { told: false, .. }));
    assert_eq!(noted.len(), 2);
}

#[test]
fn with_issei_1_7_0_a_restore_counts_each_outcome_and_the_dry_run_says_why() {
    let (mut k, f) = fake_with(false, "issei 1.7.0\n");
    *f.dry.lock().unwrap() = OUTCOME_DRY;
    level(&mut k, &[2]);
    let rows = level(&mut k, &[2, 4]);
    assert_eq!(texts(&rows).len(), 6, "five runs and the Restore row");
    assert!(hint_of(&rows[3]).starts_with("1 file LOST (backup gone): fix it by hand"));
    *f.restored.lock().unwrap() = OUTCOME_RESTORE;
    start(&mut k, &rows[5]);
    k.take_status();
    let id = start(&mut k, &rows[5]).unwrap();
    *f.dry.lock().unwrap() = OUTCOME_AFTER;
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some(
            "issei restore --run 1 --run 2 --run 3 --run 4 --run 5: put back 1 file(s), deleted \
             1 (no original), 1 back already, 1 LOST (backup gone), 1 error, stopped 0 app(s)"
        )
    );
    let v = view_text(&k, id);
    assert!(
        v.contains("run 2 · demo-ro  still open: 1 error, 1 app\n"),
        "{v}"
    );
    assert!(
        v.contains("run 4 · demo-web  still open: 1 file LOST (backup gone), 1 app\n"),
        "{v}"
    );
    match k.detail(id).map(|d| d.body) {
        Some(Body::Rich {
            run: Some(RunState::Done(e)),
            ..
        }) => assert!(e.starts_with("2 errors · exit 1 · "), "{e}"),
        other => panic!("{other:?}"),
    }
    // The rows say why from the dry run, not from the restore seen here.
    let rows = level(&mut k, &[2, 4]);
    assert_eq!(
        texts(&rows),
        ["run 2 · demo-ro", "run 4 · demo-web", "Restore 2 runs"]
    );
    let said = |k: &mut IsseiSource, rows: &[Row]| {
        let Action::Detail(d) = k.activate(&rows[0]) else {
            panic!("Enter shows the run")
        };
        (hint_of(&rows[0]), hint_of(&rows[1]), detail_text(k, d))
    };
    let (ro, web, t) = said(&mut k, &rows);
    assert_eq!(
        ro,
        "last restore failed: Permission denied: fix it, then restore again · started \
         2026-11-05 04:36 · owner dead (pid 49702) · 1 file · 0 apps (0 running)"
    );
    assert!(
        web.starts_with("1 file LOST (backup gone): fix it by hand"),
        "{web}"
    );
    assert!(!web.contains("last restore failed") && !web.contains("could not be put back"));
    assert!(
        t.contains(
            "last restore failed: Permission denied (os error 13); fix it, then restore again"
        ),
        "{t}"
    );
    assert!(!t.contains("\nerror "), "no note of the restore's own: {t}");
    // A new source (the daemon restarted) says the same.
    let (mut fresh, f) = fake_with(false, "issei 1.7.0\n");
    *f.dry.lock().unwrap() = OUTCOME_AFTER;
    level(&mut fresh, &[2]);
    let rows = level(&mut fresh, &[2, 4]);
    assert_eq!(said(&mut fresh, &rows), (ro, web, t));
}

#[test]
fn at_start_a_run_that_closed_meanwhile_reads_the_dry_run_once_more() {
    let (_, f) = fake_with(false, "issei 1.6.1\n");
    f.closed.store(true, Ordering::Relaxed);
    assert!(matches!(
        restore::auto(&*f, &|| 0),
        restore::Auto::Restored { runs: 1, .. }
    ));
    assert_eq!(dry_runs(&f), 2);
}

#[test]
fn stories_show_their_text_prep_their_branches_and_copy_a_url() {
    let (mut k, f) = fake();
    let rows = level(&mut k, &[3]);
    assert_eq!(texts(&rows), ["DEMO-1  Add a fake refund endpoint", "Help"]);
    assert_eq!(hint_of(&rows[0]), "new");
    let Action::Detail(id) = k.activate(&rows[0]) else {
        panic!("Enter shows the story")
    };
    let t = detail_text(&mut k, id);
    assert!(
        t.contains("repos       demo-shop  ~/src/demo-shop  (no branch)"),
        "{t}"
    );
    assert_eq!(k.detail(id).unwrap().title, "issei story show DEMO-1");
    assert_eq!(k.detail_keys(id), ["Ctrl+Enter prep branches"]);
    assert_eq!(k.ctrl_enter(id), Some(Op::Run(id as usize)));
    let run = k.start_run(id as usize, false, &waker()).unwrap();
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("issei story prep DEMO-1: DEMO-1: demo-shop on feature/fake-branch")
    );
    assert!(view_text(&k, run).contains("on feature/fake-branch"));
    assert!(called(&f, &["story", "prep", "DEMO-1"]));
    // No URL: said so, nothing copied.
    assert_eq!(k.copy(id, &waker()).as_deref(), Some("DEMO-1 has no URL"));
}

#[test]
fn lint_lists_errors_first_and_says_when_it_is_clean() {
    let (mut k, f) = fake();
    let rows = level(&mut k, &[4]);
    assert_eq!(rows.len(), 15);
    assert!(
        texts(&rows)[0].starts_with(
            "error  demo-shop/demo-api/local PORT: duplicate port (port 4517 also used"
        )
    );
    assert!(texts(&rows)[5].starts_with("error"));
    assert!(texts(&rows)[6].starts_with("warn "));
    assert_eq!(tag_of(&k.rows_at(&[], 0, "")[4]), "6 errors · 9 warnings");
    let Action::Detail(id) = k.activate(&rows[0]) else {
        panic!()
    };
    assert!(detail_text(&mut k, id).contains("Env › demo-shop › local › demo-api"));
    f.clean.store(true, Ordering::Relaxed);
    k.reload(&[4]);
    assert_eq!(texts(&level(&mut k, &[4])), ["(no findings)"]);
    assert_eq!(tag_of(&k.rows_at(&[], 0, "")[4]), "clean");
}

#[test]
fn doctor_and_help_are_details() {
    let (mut k, _) = fake();
    level(&mut k, &[]);
    let top = k.rows_at(&[], 0, "");
    let Action::Detail(doc) = k.activate(&top[5]) else {
        panic!()
    };
    let t = detail_text(&mut k, doc);
    assert!(t.contains("local model servers\n  aalpaca"), "{t}");
    assert_eq!(k.detail(doc).unwrap().title, "issei doctor");
    let Action::Detail(help) = k.activate(&top[7]) else {
        panic!()
    };
    assert!(detail_text(&mut k, help).contains("one env store and launcher"));
    let env_help = level(&mut k, &[1]).pop().unwrap();
    let Action::Detail(h) = k.activate(&env_help) else {
        panic!()
    };
    assert_eq!(k.detail(h).unwrap().title, "issei env --help");
}

#[test]
fn an_older_issei_says_it_needs_a_newer_one_and_help_still_works() {
    let (mut k, f) = fake_issei(true);
    for p in [[0], [1], [2], [3], [4]] {
        assert_eq!(
            texts(&level(&mut k, &p)),
            ["(needs a newer Issei (1.4.0 or later))"],
            "{p:?}"
        );
    }
    assert!(
        !calls(&f).iter().any(|c| c[0] == "list"),
        "the version said so: no call made"
    );
    let top = k.rows_at(&[], 0, "");
    let Action::Detail(doc) = k.activate(&top[5]) else {
        panic!()
    };
    assert_eq!(
        detail_text(&mut k, doc),
        "failed: needs a newer Issei (1.4.0 or later)"
    );
    let Action::Detail(help) = k.activate(&top[7]) else {
        panic!()
    };
    assert!(detail_text(&mut k, help).contains("one env store and launcher"));
}

#[test]
fn a_usage_error_from_a_new_issei_also_means_a_newer_one_is_needed() {
    // An Issei that says 1.5.0 but answers clap's `unrecognized
    // subcommand`: the same row, from the call's stderr.
    let (mut k, f) = fake_with(true, "issei 1.5.0\n");
    assert_eq!(
        texts(&level(&mut k, &[3])),
        ["(needs a newer Issei (1.4.0 or later))"]
    );
    assert!(called(&f, &["story", "list", "--json"]), "it was asked");
    // A launch says so in its view and the footer.
    let launches = level(&mut k, &[2]);
    assert_eq!(texts(&launches), ["(needs a newer Issei (1.4.0 or later))"]);
}

#[test]
fn open_issei_lists_the_ply_sessions_and_types_issei() {
    let (mut k, _) = fake();
    k.ply = Some(Arc::new(crate::sources::kludge::tests::FakePly {
        ls: "* work\nside\npluck-x\n".into(),
        calls: Mutex::new(Vec::new()),
    }));
    let rows = level(&mut k, &[8]);
    assert_eq!(
        texts(&rows),
        ["work", "side", &format!("({})", crate::ply::OLDER)]
    );
    assert_eq!(
        k.activate(&rows[0]),
        Action::Issei(Op::TypeInto {
            session: "work".into(),
            attached: true,
            argv: vec!["/x/issei".into()],
        })
    );
}

// ───────── 3.16.0: where a launch runs (Ply 2.7.0), env policies ─────────

/// What `ply ls --json` lists for these tests (the measured shape): the
/// project's session `demo` (an idle shell in `demo-shop/api`, and the
/// tab `ply run` answers with, `RUN`'s pane 1) and another live one.
const PLY_LS: &str = r#"[{"last_used":0,"live":true,"name":"demo","tabs":[{"active":false,"index":0,"name":"1","panes":[{"cwd":"/Users/me/src/demo-shop/api","focused":false,"id":0,"idle":true,"index":1,"name":"","process":"zsh","title":""}]},{"active":true,"index":1,"name":"2","panes":[{"cwd":"/Users/me/src/demo-shop","focused":true,"id":1,"idle":false,"index":1,"name":"run - demo-shop","process":"bash","title":""}]}],"windows_open":1},{"last_used":1762362000,"live":true,"name":"notes","tabs":[{"active":true,"index":0,"name":"1","panes":[{"cwd":"/Users/me/notes","focused":true,"id":3,"idle":true,"index":1,"name":"","process":"zsh","title":""}]}],"windows_open":0}]"#;

/// The fake Issei (`version`) with a fake Ply 2.7.0 listing `ls`.
fn with_ply(
    version: &'static str,
    ply_version: &'static str,
    ls: &str,
) -> (IsseiSource, Arc<Fake>, Arc<crate::ply::tests::FakePly>) {
    with_fake_ply(version, crate::ply::tests::FakePly::new(ply_version, ls))
}

fn with_fake_ply(
    version: &'static str,
    ply: crate::ply::tests::FakePly,
) -> (IsseiSource, Arc<Fake>, Arc<crate::ply::tests::FakePly>) {
    let (mut k, f) = fake_with(false, version);
    let ply = Arc::new(ply);
    k.ply = Some(ply.clone());
    // The version known, as the first visit asks it.
    k.visit(&[], "", &waker());
    let t = Instant::now();
    while k.ply_probe.runs().is_none() && t.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(5));
    }
    (k, f, ply)
}

fn node_of_row(r: &Row) -> usize {
    id_of(r) as usize
}

/// The footer lines until one holds `want` (2 s at most).
fn status_with(k: &mut IsseiSource, want: &str) -> String {
    let t = Instant::now();
    loop {
        k.receive();
        if let Some(s) = k.take_status()
            && s.contains(want)
        {
            return s;
        }
        if t.elapsed() > Duration::from_secs(2) {
            return format!("no status with {want:?}");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn with_ply_2_7_a_launch_asks_where_and_runs_in_a_new_pane_of_the_window_open() {
    let (mut k, f, ply) = with_ply("issei 1.5.0\n", "ply 2.7.0\n", PLY_LS);
    let launches = [shop(&mut k)];
    assert_eq!(k.keys(&launches[0])[0], "Enter run");
    pick_shop(&mut k, &launches[0]);
    let pick = [2, PICK];
    let rows = level(&mut k, &pick);
    assert_eq!(
        texts(&rows),
        [
            "demo · new pane here",
            "demo · new tab",
            "notes",
            "New terminal session demo-shop in ~/src/demo-shop",
            "Here in Pluck",
        ]
    );
    assert_eq!(
        k.crumbs(&pick).last().map(String::as_str),
        Some("Where should this run?")
    );
    assert_eq!(
        k.take_preselect(&pick),
        Some(0),
        "nothing kept: a new pane in the window open"
    );
    assert_eq!(k.take_preselect(&pick), None, "taken once");
    let Action::Issei(Op::RunIn(place)) = k.activate(&rows[0]) else {
        panic!("a place")
    };
    assert_eq!(k.run_in(place, &waker()), RunIn::Started);
    assert_eq!(
        status_with(&mut k, "running in Ply"),
        "run - demo-shop: running in Ply demo · tab 2"
    );
    // A new pane beside the focused one (not a second window), the
    // launch PATH handed on, the launch's human output.
    let run = ply.calls().into_iter().find(|c| c[0] == "run").unwrap();
    assert_eq!(&run[..4], ["run", "demo", "--split", "right"]);
    assert!(!run.contains(&"--new".to_string()) && !run.contains(&"--tab".to_string()));
    let title = run.iter().position(|a| a == "--title").unwrap();
    assert_eq!(run[title + 1], "run - demo-shop");
    assert!(run.contains(&"--keep".to_string()));
    let tail = run.iter().position(|a| a == "--").unwrap();
    assert_eq!(
        run[tail + 1..],
        [
            "/x/issei",
            "launch",
            "demo-shop",
            "--env",
            "local",
            "--mode",
            "run"
        ]
    );
    let envs = ply.envs.lock().unwrap().clone();
    assert_eq!(envs[0][0].0, "PATH");
    assert!(
        !calls(&f).iter().any(|c| c[0] == "launch"),
        "nothing launched here"
    );
    assert_eq!(
        k.places.get("issei:demo-shop").map(String::as_str),
        Some("ply-pane:demo")
    );
    // 3.49.0: no "Running in Ply" row above Run; its Run row says so.
    let top = level(&mut k, &[2]);
    assert_eq!(texts(&top)[0], "shop-dev-debug");
    assert!(!texts(&top).contains(&"run - demo-shop".to_string()));
    let row = shop(&mut k);
    assert_eq!(hint_of(&row), "in Ply demo · tab 2 · pane 1");
    assert!(
        tag_of(&row).starts_with("local · run: running "),
        "{}",
        tag_of(&row)
    );
    assert_eq!(
        k.keys(&row)[..3],
        ["Enter run", "Shift+Enter debug", "Ctrl+k stop"]
    );
    let Some(Op::Show(tab)) = k.ctrl_o(id_of(&row)) else {
        panic!("Ctrl+o: its tab's details")
    };
    assert!(detail_text(&mut k, tab).contains("SIGHUP"));
    // Ctrl+k on the Run row: close-pane for that pane, once ls shows it
    // is ours.
    assert_eq!(k.stop(id_of(&row), &waker()).as_deref(), Some("stopping…"));
    assert_eq!(
        status_with(&mut k, "SIGHUP"),
        "run - demo-shop: stopping… (SIGHUP sent through Ply)"
    );
    assert!(ply.calls().iter().any(|c| c == &["close-pane", "1"]));
    // A row with nothing of it in Ply is never closed.
    let closes = || ply.calls().iter().filter(|c| c[0] == "close-pane").count();
    let before = closes();
    let web = run_row(&mut k, "demo-web");
    assert_eq!(
        k.stop(id_of(&web), &waker()).as_deref(),
        Some("demo-web: nothing of it runs")
    );
    assert_eq!(closes(), before);
}

/// Ply 2.8.0 (3.16.1): `Ctrl+k` names the session and the title it gave
/// the tab, and Ply's refusal (the pane changed hands since the `ls`)
/// reads as nothing closed.
#[test]
fn with_ply_2_8_ctrl_k_closes_the_pane_checked_and_says_a_mismatch_plainly() {
    for (refusal, want) in [
        (None, "run - demo-shop: stopping… (SIGHUP sent through Ply)"),
        (
            Some("Error: pane 1 is named \"something else\", not \"run - demo-shop\""),
            "run - demo-shop: that tab is no longer Pluck's launch; nothing closed",
        ),
    ] {
        let mut fake = crate::ply::tests::FakePly::new("ply 2.8.0\n", PLY_LS);
        fake.close_err = refusal;
        let (mut k, _f, ply) = with_fake_ply("issei 1.5.0\n", fake);
        let n = shop_launch(&mut k, false);
        k.set_picker(n);
        let rows = level(&mut k, &[2, PICK]);
        let Action::Issei(Op::RunIn(place)) = k.activate(&rows[0]) else {
            panic!("a place")
        };
        assert_eq!(k.run_in(place, &waker()), RunIn::Started);
        status_with(&mut k, "running in Ply");
        let row = shop(&mut k);
        assert_eq!(k.stop(id_of(&row), &waker()).as_deref(), Some("stopping…"));
        assert_eq!(status_with(&mut k, "run - demo-shop: "), want);
        let closes: Vec<Vec<String>> = ply
            .calls()
            .into_iter()
            .filter(|c| c[0] == "close-pane")
            .collect();
        assert_eq!(
            closes,
            [crate::ply::close_args("demo", 1, "run - demo-shop", true)]
        );
    }
}

#[test]
fn the_place_picked_last_is_highlighted_and_here_runs_in_the_panel() {
    let (mut k, f, _ply) = with_ply("issei 1.5.0\n", "ply 2.7.0\n", PLY_LS);
    let n = shop_launch(&mut k, false);
    k.set_picker(n);
    let pick = [2, PICK];
    let rows = level(&mut k, &pick);
    assert_eq!(texts(&rows)[4], "Here in Pluck");
    let Action::Issei(Op::RunIn(here)) = k.activate(&rows[4]) else {
        panic!()
    };
    assert_eq!(k.run_in(here, &waker()), RunIn::Here(n));
    assert_eq!(
        k.places.get("issei:demo-shop").map(String::as_str),
        Some("here")
    );
    // The panel starts it here (as before 3.16.0).
    let id = k.start_run(n, false, &waker()).unwrap();
    k.stop(id, &waker());
    status_soon(&mut k);
    assert!(calls(&f).iter().any(|c| c[0] == "launch"));
    assert!(
        !view_text(&k, id).contains(crate::ply::OLDER),
        "Ply 2.7.0 is there: no note"
    );
    // Next time: Here in Pluck is highlighted.
    k.set_picker(n);
    level(&mut k, &pick);
    assert_eq!(k.take_preselect(&pick), Some(4));
}

#[test]
fn a_prod_launch_in_ply_asks_twice_and_a_typed_name_is_a_new_session() {
    let (mut k, _f, ply) = with_ply("issei 1.5.0\n", "ply 2.7.0\n", PLY_LS);
    set_env(&mut k, "demo-shop", "prod");
    let row = shop(&mut k);
    let Action::Issei(Op::Launch {
        row: r,
        test: false,
    }) = k.activate(&row)
    else {
        panic!("Enter launches the row")
    };
    // The row asks: the first Enter only arms it, nothing opens.
    assert_eq!(k.launch_row(r, false, &waker()), RowLaunch::Wait);
    assert_eq!(k.take_status().as_deref(), Some(PROD_AGAIN));
    // 3.49.0: the second Enter: its tab of session `issei`, no question.
    assert_eq!(k.launch_row(r, false, &waker()), RowLaunch::InPly);
    status_with(&mut k, "running in Ply");
    let run = ply.calls().into_iter().rfind(|c| c[0] == "run").unwrap();
    assert_eq!(&run[..4], ["run", "issei", "--new", "--tab"]);
    let tail = run.iter().position(|a| a == "--").unwrap();
    assert!(
        run[tail..].windows(2).any(|w| w == ["--env", "prod"]),
        "{run:?}"
    );
    // The launch picker (Branch's level, reached directly now) still asks
    // twice for prod itself.
    let n = shop_launch(&mut k, false);
    k.prod_ok = Some((k.nodes[n].item.clone(), Instant::now()));
    k.set_picker(n);
    let pick = [2, PICK];
    let rows = level(&mut k, &pick);
    // Confirmed on the row: the place runs it on one Enter.
    assert_eq!(k.keys(&rows[0]), ["Enter run it there"]);
    assert_eq!(texts(&rows)[2], "notes");
    let Action::Issei(Op::RunIn(p)) = k.activate(&rows[2]) else {
        panic!()
    };
    assert_eq!(k.run_in(p, &waker()), RunIn::Started);
    status_with(&mut k, "running in Ply");
    assert!(ply.calls().iter().any(|c| c[0] == "run" && c[1] == "notes"));
    // Its confirm used up (or a picker reached another way): the place
    // asks twice itself, as before.
    let runs = |p: &crate::ply::tests::FakePly| p.calls().iter().filter(|c| c[0] == "run").count();
    let before = runs(&ply);
    k.set_picker(n);
    let rows = level(&mut k, &pick);
    assert_eq!(k.keys(&rows[0]), ["Enter run it there (twice: prod)"]);
    let Action::Issei(Op::RunIn(p)) = k.activate(&rows[2]) else {
        panic!()
    };
    assert_eq!(k.run_in(p, &waker()), RunIn::Wait);
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("prod: Enter again within 3 s to launch in Ply")
    );
    assert_eq!(runs(&ply), before);
    assert_eq!(k.run_in(p, &waker()), RunIn::Started);
    status_with(&mut k, "running in Ply");
    // A name typed at the picker: a new session of that name.
    set_env(&mut k, "demo-shop", "local");
    let n = shop_launch(&mut k, false);
    k.set_picker(n);
    level(&mut k, &pick);
    k.visit(&pick, "my proj", &waker());
    let rows = k.rows_at(&pick, 0, "my proj");
    let last = rows.last().unwrap();
    assert_eq!(
        texts(std::slice::from_ref(last)),
        ["New terminal session my-proj in ~/src/demo-shop"]
    );
    assert_eq!(k.keys(last), ["Enter run it there"]);
    let Action::Issei(Op::RunTyped { of, place }) = k.activate(last) else {
        panic!("{:?}", k.activate(last))
    };
    assert_eq!(place, crate::ply::Place::New("my-proj".into()));
    assert_eq!(k.run_at(of, place, &waker()), RunIn::Started);
    status_with(&mut k, "running in Ply");
    let run = ply.calls().into_iter().rfind(|c| c[0] == "run").unwrap();
    assert_eq!(&run[..4], ["run", "my-proj", "--tab", "--new"]);
}

#[test]
fn below_ply_2_7_a_launch_runs_here_and_its_view_says_so() {
    let (mut k, f, ply) = with_ply("issei 1.5.0\n", "ply 2.6.1\n", "");
    let r = shop(&mut k);
    assert_eq!(k.keys(&r)[0], "Enter run");
    let id = start(&mut k, &r).unwrap();
    let t = Instant::now();
    while !view_text(&k, id).contains("all up") && t.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(view_text(&k, id).starts_with(crate::ply::OLDER));
    k.stop(id, &waker());
    status_soon(&mut k);
    assert!(calls(&f).iter().any(|c| c[0] == "launch"));
    assert!(!ply.calls().iter().any(|c| c[0] == "run"));
    // A picker opened before the version was known: Here in Pluck only.
    let n = shop_launch(&mut k, false);
    k.set_picker(n);
    let rows = level(&mut k, &[2, PICK]);
    assert_eq!(texts(&rows), ["Here in Pluck"]);
    assert_eq!(hint_of(&rows[0]), crate::ply::OLDER);
}

#[test]
fn open_issei_with_ply_2_7_runs_issei_in_a_new_pane_of_the_window_open() {
    let (mut k, _f, ply) = with_ply("issei 1.5.0\n", "ply 2.7.0\n", PLY_LS);
    let rows = level(&mut k, &[8]);
    assert_eq!(
        texts(&rows),
        [
            "demo · new pane here",
            "demo · new tab",
            "notes",
            "New terminal session issei in ~"
        ]
    );
    let Action::Issei(Op::RunIn(p)) = k.activate(&rows[0]) else {
        panic!()
    };
    assert_eq!(k.run_in(p, &waker()), RunIn::Started);
    status_with(&mut k, "running in Ply");
    let run = ply.calls().into_iter().find(|c| c[0] == "run").unwrap();
    assert_eq!(&run[..4], ["run", "demo", "--split", "right"]);
    assert!(!run.contains(&"--keep".to_string()));
    assert_eq!(run.last().map(String::as_str), Some("/x/issei"));
    assert!(!ply.calls().iter().any(|c| c[0] == "send"), "never typed");
    assert!(k.ply_runs.is_empty(), "not a launch to track");
}

#[test]
fn issei_1_8_an_apps_env_policy_is_set_and_a_one_off_one_reaches_the_launch() {
    let (mut k, f) = fake_with(false, "issei 1.8.0\n");
    let apps = level(&mut k, &[0, 0]);
    assert_eq!(texts(&apps), ["demo-api"]);
    let app = level(&mut k, &[0, 0, 0]);
    assert_eq!(texts(&app), ["Details", "Env policy: replace (inherited)"]);
    assert_eq!(
        k.activate(&app[0]),
        Action::Detail(id_of(&app[0])),
        "its details"
    );
    assert!(detail_text(&mut k, id_of(&app[0])).contains("env policy  replace (inherited)"));
    let picks = level(&mut k, &[0, 0, 0, 1]);
    assert_eq!(
        texts(&picks),
        ["replace", "issei-wins", "project-wins", "inherit"]
    );
    assert_eq!(tag_of(&picks[3]), "current");
    let Action::Issei(Op::SetPolicy(p)) = k.activate(&picks[2]) else {
        panic!()
    };
    assert_eq!(
        k.set_policy(p, &waker()).as_deref(),
        Some("setting demo-api's env policy to project-wins…")
    );
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("demo-api: env policy project-wins (set)")
    );
    assert!(called(
        &f,
        &[
            "app",
            "set",
            "demo",
            "demo-api",
            "--env-policy",
            "project-wins",
            "--json"
        ]
    ));
    let picks = level(&mut k, &[0, 0, 0, 1]);
    assert_eq!(tag_of(&picks[2]), "current");
    assert_eq!(tag_of(&picks[3]), "");
    assert_eq!(
        texts(&level(&mut k, &[0, 0, 0]))[1],
        "Env policy: project-wins (set)"
    );
    // The root's search still finds the app (a group now).
    k.visit_root("", &waker());
    let hits = k.rows(0, "demo-api");
    assert!(
        texts(&hits).contains(&"demo-api".to_string()),
        "{:?}",
        texts(&hits)
    );
    // The launch row (Run › demo, after the two profiles): the policy it
    // will use; Ctrl+p a one-off one.
    let launches = [run_row(&mut k, "demo")];
    assert!(
        hint_of(&launches[0]).ends_with(" · env policy project-wins"),
        "{}",
        hint_of(&launches[0])
    );
    assert!(
        k.keys(&launches[0])
            .contains(&"Ctrl+p env policy".to_string())
    );
    let id = id_of(&launches[0]);
    assert_eq!(
        k.cycle_policy(id).as_deref(),
        Some("next launch: --env-policy replace (Ctrl+p again for the next one)")
    );
    k.cycle_policy(id);
    let launches = [run_row(&mut k, "demo")];
    assert!(hint_of(&launches[0]).ends_with(" · env policy issei-wins (one-off)"));
    let run = start(&mut k, &launches[0]).unwrap();
    k.stop(run, &waker());
    status_soon(&mut k);
    assert!(called(
        &f,
        &[
            "launch",
            "demo",
            "--env",
            "local",
            "--mode",
            "run",
            "--env-policy",
            "issei-wins",
            "--force",
            "--json"
        ]
    ));
    let launches = [run_row(&mut k, "demo")];
    assert!(!hint_of(&launches[0]).contains("one-off"), "used up");
    // Round the three and back to the apps' own.
    for _ in 0..3 {
        k.cycle_policy(id);
    }
    assert_eq!(
        k.cycle_policy(id).as_deref(),
        Some("next launch: each app's own env policy")
    );
}

#[test]
fn before_issei_1_8_there_is_no_env_policy() {
    let (mut k, _f) = fake();
    let apps = level(&mut k, &[0, 0]);
    assert!(
        matches!(&apps[0], Row::Node { child: None, .. }),
        "a leaf, as before"
    );
    let launches = [shop(&mut k)];
    assert!(!hint_of(&launches[0]).contains("env policy"));
    assert_eq!(
        k.cycle_policy(id_of(&launches[0])).as_deref(),
        Some(parse::POLICY_NEWER)
    );
}

const STORE_NO_KEY: &str = include_str!("../testdata/issei-store-no-key.txt");
const STORE_WRONG_KEY: &str = include_str!("../testdata/issei-store-wrong-key.txt");

/// A row's error detail.
fn failed_detail(k: &IsseiSource, row: &Row) -> String {
    match k.detail(id_of(row)).map(|d| d.body) {
        Some(Body::Failed(e)) => e,
        _ => panic!("an error row"),
    }
}

#[test]
fn a_store_this_mac_cannot_open_says_its_line_in_each_level() {
    let (mut k, f) = fake_with(false, "issei 2.0.0\n");
    *f.broken.lock().unwrap() = Some(STORE_NO_KEY);
    let line = STORE_NO_KEY.trim_end();
    assert!(line.starts_with("issei: the store is encrypted but this Mac's Keychain"));
    // Projects, Env, Run, Stories (`call`) and Lint (`call_stdout`): the
    // line alone, no exit code, never an empty list or `failed`.
    for p in [[0], [1], [2], [3], [4]] {
        let rows = level(&mut k, &p);
        assert_eq!(texts(&rows), [format!("({line})")], "{p:?}");
        assert_eq!(failed_detail(&k, &rows[0]), line, "{p:?}");
    }
    assert!(called(&f, &["lint", "--json"]));
    // Run › Restore after a crash.
    *f.broken.lock().unwrap() = None;
    k.reload(&[2]);
    let run = level(&mut k, &[2]);
    let restore = run
        .iter()
        .position(|r| texts(std::slice::from_ref(r))[0].starts_with("Restore"))
        .expect("a Restore row");
    *f.broken.lock().unwrap() = Some(STORE_WRONG_KEY);
    let wrong = STORE_WRONG_KEY.trim_end();
    assert_eq!(texts(&level(&mut k, &[2, restore])), [format!("({wrong})")]);
    // Doctor: its detail.
    let top = k.rows_at(&[], 0, "");
    let Action::Detail(doc) = k.activate(&top[5]) else {
        panic!()
    };
    assert_eq!(detail_text(&mut k, doc), format!("failed: {wrong}"));
}

#[test]
fn a_store_closed_meanwhile_says_its_line_in_the_footer() {
    let (mut k, f) = fake();
    let p = env_keys(&mut k, 1);
    let keys = k.rows_at(&p, 0, "");
    let launches = [shop(&mut k)];
    let line = STORE_NO_KEY.trim_end();
    *f.broken.lock().unwrap() = Some(STORE_NO_KEY);
    // Ctrl+e: revealing the project's values.
    assert_eq!(
        k.toggle_env_reveal(&p, &waker()).as_deref(),
        Some("revealing…")
    );
    assert_eq!(status_soon(&mut k).as_deref(), Some(line));
    // Ctrl+n: a new key's save.
    assert!(k.begin_new(&p, None));
    k.name_edit("NEW_KEY").unwrap();
    k.save_edit("fake-new-value", &waker());
    assert_eq!(status_soon(&mut k).as_deref(), Some(line));
    // Enter on a key: its value for the edit field (the error ends it).
    let Action::Issei(Op::EditKey(n)) = k.activate(&keys[1]) else {
        panic!("Enter edits")
    };
    k.begin_edit(n, &waker());
    let t = Instant::now();
    let got = loop {
        if let Some(v) = k.take_edit_value() {
            break v;
        }
        assert!(t.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(got, Err(line.to_string()));
    // Ctrl+Backspace twice.
    k.delete_key(id_of(&keys[1]), &waker());
    k.delete_key(id_of(&keys[1]), &waker());
    assert_eq!(status_soon(&mut k).as_deref(), Some(line));
    // A launch: its view has the line, the footer the line alone.
    let id = start(&mut k, &launches[0]).expect("a run view");
    assert_eq!(status_soon(&mut k).as_deref(), Some(line));
    assert!(view_text(&k, id).contains(line), "{}", view_text(&k, id));
    assert_eq!(tag_of(&shop(&mut k)), "local · failed");
}

#[test]
fn another_failure_reads_as_before() {
    let (mut k, f) = fake();
    let p = env_keys(&mut k, 1);
    let keys = k.rows_at(&p, 0, "");
    let launches = [shop(&mut k)];
    *f.broken.lock().unwrap() = Some("issei: database is locked\n");
    k.delete_key(id_of(&keys[1]), &waker());
    k.delete_key(id_of(&keys[1]), &waker());
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("GREETING: issei: database is locked (exit 1)")
    );
    start(&mut k, &launches[0]).expect("a run view");
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("issei launch demo-shop --env local --mode run: database is locked")
    );
    k.reload(&[]);
    k.take_status();
    let rows = level(&mut k, &[0]);
    assert_eq!(texts(&rows), ["(issei: database is locked (exit 1))"]);
    assert_eq!(
        failed_detail(&k, &rows[0]),
        "issei: database is locked (exit 1)"
    );
}

// ───────── live, on a scratch Issei store (`#[ignore]`) ─────────

/// The real Issei on the scratch store `ISSEI_HOME` names, with a scratch
/// `HOME`: refused unless both are set and neither is the user's.
fn live() -> IsseiSource {
    let home = std::env::var("HOME").unwrap_or_default();
    let store = std::env::var("ISSEI_HOME").expect("ISSEI_HOME: a scratch store");
    assert!(
        !(home.starts_with("/Users/") && home.matches('/').count() == 2),
        "HOME must be a scratch dir, not {home}"
    );
    assert!(!store.contains(".config/issei"), "not the real store");
    let bin = detect().expect("issei installed");
    let mut k = IsseiSource::new(bin);
    // `PLUCK_ISSEI_TOOLS_HOME`: where the launch PATH looks for the tool
    // directories (only checked to exist), so a run with launchd's PATH
    // shows what the daemon's launch gets.
    k.home = Some(PathBuf::from(
        std::env::var("PLUCK_ISSEI_TOOLS_HOME").unwrap_or(home),
    ));
    k
}

fn live_level(k: &mut IsseiSource, path: &[usize]) -> Vec<Row> {
    let t = Instant::now();
    loop {
        k.visit(path, "", &waker());
        if !loading(k, path) || t.elapsed() > Duration::from_secs(10) {
            return k.rows_at(path, 0, "");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn print_rows(what: &str, rows: &[Row]) {
    for r in rows {
        if let Row::Node { text, tag, dim, .. } = r {
            // Names, never a value (hints hold values).
            eprintln!("{what}: {}{text} [{tag}]", if *dim { "(dim) " } else { "" });
        }
    }
}

/// Every level against the real Issei, a key edited, added and deleted,
/// a launch stopped with SIGTERM and its `.env` checked. Run with
/// `ISSEI_HOME=$S/store HOME=$S/home` on a store holding `demo-shop`
/// (fake values; its `api/.env` holds `ORIGINAL_ENV=keep-me`).
#[test]
#[ignore]
fn issei_live_scratch_levels_edits_and_a_launch() {
    let mut k = live();
    // The launch runs here in Pluck: with a Ply, Enter on a Run row
    // (3.24.0) asks where first, and this test never talks to the user's
    // Ply.
    k.ply = None;
    let t = Instant::now();
    let top = live_level(&mut k, &[0]);
    eprintln!("projects listed in {} ms", t.elapsed().as_millis());
    print_rows("projects", &top);
    assert_eq!(texts(&top)[0], "demo-shop");
    let apps = live_level(&mut k, &[0, 0]);
    print_rows("demo-shop", &apps);
    // Env: masked, revealed, masked again.
    live_level(&mut k, &[1]);
    live_level(&mut k, &[1, 0]);
    let p = [1, 0, 0, 0];
    let keys = live_level(&mut k, &p);
    print_rows("local demo-api", &keys);
    let i = texts(&keys).iter().position(|t| t == "API_TOKEN").unwrap();
    assert_eq!(hint_of(&keys[i]), "••••••••", "masked");
    k.toggle_env_reveal(&p, &waker());
    let t = Instant::now();
    while !k.env.shows_secrets("demo-shop") && t.elapsed() < Duration::from_secs(5) {
        k.visit(&p, "", &waker());
        std::thread::sleep(Duration::from_millis(5));
    }
    let shown = hint_of(&k.rows_at(&p, 0, "")[i]);
    eprintln!(
        "revealed: {}",
        if shown.starts_with("fake-") {
            "a fake value"
        } else {
            "?"
        }
    );
    assert!(shown.starts_with("fake-"));
    k.visit(&[1], "", &waker());
    assert!(!k.env.shows_secrets("demo-shop"));
    // Edit, add, delete.
    let keys = live_level(&mut k, &p);
    let Action::Issei(Op::EditKey(n)) = k.activate(&keys[i]) else {
        panic!()
    };
    k.begin_edit(n, &waker());
    let t = Instant::now();
    let got = loop {
        if let Some(v) = k.take_edit_value() {
            break v;
        }
        assert!(t.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(got.unwrap().starts_with("fake-"));
    k.save_edit("fake-token-live-1111", &waker());
    eprintln!("save: {:?}", status_soon(&mut k));
    live_level(&mut k, &p);
    assert!(k.begin_new(&p, None));
    k.name_edit("PLUCK_LIVE_KEY").unwrap();
    k.save_edit("fake-live-value", &waker());
    eprintln!("add: {:?}", status_soon(&mut k));
    let keys = live_level(&mut k, &p);
    let j = texts(&keys)
        .iter()
        .position(|t| t == "PLUCK_LIVE_KEY")
        .expect("the new key is listed");
    eprintln!("delete 1: {:?}", k.delete_key(id_of(&keys[j]), &waker()));
    k.delete_key(id_of(&keys[j]), &waker());
    eprintln!("delete 2: {:?}", status_soon(&mut k));
    let keys = live_level(&mut k, &p);
    assert!(!texts(&keys).contains(&"PLUCK_LIVE_KEY".to_string()));
    // Run: a launch, stopped with SIGTERM. Since 3.24.0 a project is one
    // Run row (its env on the row, no launch children): Enter on it
    // launches, here in Pluck without a Ply.
    let run = live_level(&mut k, &[2]);
    print_rows("run", &run);
    let shop = texts(&run).iter().position(|t| t == "demo-shop").unwrap();
    let id = start(&mut k, &run[shop]).expect("a run view");
    let t = Instant::now();
    while !view_text(&k, id).contains("all up") && t.elapsed() < Duration::from_secs(30) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let up_in = t.elapsed();
    eprintln!(
        "all up in {} ms; tag {}",
        up_in.as_millis(),
        tag_of(&live_level(&mut k, &[2])[shop])
    );
    assert!(
        view_text(&k, id).contains("all up"),
        "{}",
        view_text(&k, id)
    );
    let probe = std::net::TcpStream::connect("127.0.0.1:4517").is_ok();
    eprintln!("port 4517 answers while up: {probe}");
    let stopped = Instant::now();
    eprintln!("{:?}", k.stop(id, &waker()));
    let status = status_soon_long(&mut k);
    eprintln!("down in {} ms: {status:?}", stopped.elapsed().as_millis());
    let v = view_text(&k, id);
    for l in v
        .lines()
        .filter(|l| !l.contains(" | ") && !l.contains(" ! "))
    {
        eprintln!("view: {l}");
    }
    assert!(v.contains("torn down · 1 file restored"));
    // The row's tag: its env, then its last launch's state.
    assert_eq!(tag_of(&live_level(&mut k, &[2])[shop]), "local · stopped");
    let free = std::net::TcpStream::connect("127.0.0.1:4517").is_err();
    eprintln!("port 4517 free after: {free}");
    assert!(free);
    // Lint, doctor, stories.
    let lint = live_level(&mut k, &[4]);
    eprintln!(
        "lint: {} finding(s), tag {}",
        lint.len(),
        tag_of(&k.rows_at(&[], 0, "")[4])
    );
    let top = k.rows_at(&[], 0, "");
    let Action::Detail(doc) = k.activate(&top[5]) else {
        panic!()
    };
    let d = detail_text(&mut k, doc);
    eprintln!("doctor: {}", d.lines().next().unwrap_or(""));
    let stories = live_level(&mut k, &[3]);
    print_rows("stories", &stories);
}

/// The restore at start and the Restore level against the real Issei
/// (1.6.1) on a scratch store holding a run whose issei is gone
/// (`demo-web`), one with no owner (`demo-pay`) and a launch running in
/// a terminal (`demo-shop`). Only the first may be restored at start; the
/// level lists all three, and its Restore row restores the ownerless one
/// by id while the running launch is skipped. Prints counts and names,
/// never a value.
#[test]
#[ignore]
fn issei_live_scratch_restore() {
    let mut k = live();
    let bin = detect().unwrap();
    let t = Instant::now();
    let got = restore::auto(&cli::Bin(bin), &|| 0);
    eprintln!("at start: {got:?} in {} ms", t.elapsed().as_millis());
    assert!(
        matches!(
            got,
            restore::Auto::Restored {
                runs: 1,
                left: 1,
                ..
            }
        ),
        "{got:?}"
    );
    let run = live_level(&mut k, &[2]);
    let i = texts(&run)
        .iter()
        .position(|t| t == "Restore after a crash")
        .unwrap();
    let rows = live_level(&mut k, &[2, i]);
    for r in &rows {
        eprintln!(
            "restore level: {} · {} [{}]",
            texts(std::slice::from_ref(r))[0],
            hint_of(r),
            tag_of(r)
        );
    }
    let now = rows.last().unwrap().clone();
    assert!(texts(std::slice::from_ref(&now))[0].starts_with("Restore 1 run"));
    start(&mut k, &now);
    k.take_status();
    let id = start(&mut k, &now).unwrap();
    let status = status_soon_long(&mut k);
    eprintln!("restore: {status:?}");
    for l in view_text(&k, id).lines() {
        eprintln!("view: {l}");
    }
    let rows = live_level(&mut k, &[2, i]);
    eprintln!("after: {:?}", texts(&rows));
}

/// What a row with a lost backup starts with: 1.6.2's note of the last
/// restore, 1.6.3's LOST from the dry run.
fn said_lost(hint: &str) -> bool {
    hint.starts_with("1 file could not be put back")
        || hint.starts_with("1 file LOST (backup gone): fix it by hand")
}

/// Issei 1.6.2 (or 1.6.3) against a scratch store holding a run whose issei is gone,
/// its npm app still running and its `.env.issei.bak` deleted
/// (`demo-pay`), and a launch running in a terminal (`demo-shop`). The
/// restore at start stops the app and cannot put the file back (exit 1,
/// a result, noted); the level then lists that run with its file and
/// says to fix it by hand, and the Restore row's restore fails the same
/// way. Prints counts, names and the scratch paths, never a value.
#[test]
#[ignore]
fn issei_live_scratch_restore_lost() {
    let mut k = live();
    let bin = detect().unwrap();
    let t = Instant::now();
    let got = restore::at_start_with(&cli::Bin(bin), &|| 0);
    eprintln!("at start: {got:?} in {} ms", t.elapsed().as_millis());
    assert!(
        matches!(
            got,
            restore::Auto::Restored {
                runs: 1,
                errors: 1,
                ..
            }
        ),
        "{got:?}"
    );
    let run = live_level(&mut k, &[2]);
    let i = texts(&run)
        .iter()
        .position(|t| t == "Restore after a crash")
        .unwrap();
    let show = |rows: &[Row]| {
        for r in rows {
            eprintln!(
                "restore level: {} · {} [{}]",
                texts(std::slice::from_ref(r))[0],
                hint_of(r),
                tag_of(r)
            );
        }
    };
    let rows = live_level(&mut k, &[2, i]);
    show(&rows);
    assert!(
        said_lost(&hint_of(&rows[0])),
        "the restore at start's errors (1.6.3: the dry run's LOST)"
    );
    let now = rows.last().unwrap().clone();
    start(&mut k, &now);
    k.take_status();
    let id = start(&mut k, &now).unwrap();
    let status = status_soon_long(&mut k);
    eprintln!("restore: {status:?}");
    for l in view_text(&k, id).lines() {
        eprintln!("view: {l}");
    }
    let status = status.unwrap();
    assert!(
        status.ends_with(", 1 error") || status.contains(", 1 not put back,"),
        "{status}"
    );
    let rows = live_level(&mut k, &[2, i]);
    show(&rows);
    assert!(said_lost(&hint_of(&rows[0])));
    let Action::Detail(d) = k.activate(&rows[0]) else {
        panic!("Enter shows the run")
    };
    for l in detail_text(&mut k, d).lines() {
        eprintln!("detail: {l}");
    }
}

/// Issei 1.6.3 against a scratch store holding four runs whose issei is
/// gone, one per file state: `demo-shop` (backup), `demo-web` (its
/// `.env.issei.bak` deleted: lost), `demo-pay` (that, and its `.env`
/// rewritten by hand: resolved), `demo-new` (no original: delete). The
/// level says LOST before any restore; the restore at start restores all
/// four, counts the lost file and leaves its run, which the level then
/// lists alone. Prints counts, names and the scratch paths, never a value.
#[test]
#[ignore]
fn issei_live_scratch_restore_states() {
    let show = |what: &str, rows: &[Row]| {
        for r in rows {
            eprintln!(
                "{what}: {} · {} [{}]",
                texts(std::slice::from_ref(r))[0],
                hint_of(r),
                tag_of(r)
            );
        }
    };
    let restore_level = |k: &mut IsseiSource| {
        let run = live_level(k, &[2]);
        let i = texts(&run)
            .iter()
            .position(|t| t == "Restore after a crash")
            .unwrap();
        live_level(k, &[2, i])
    };
    let mut k = live();
    let rows = restore_level(&mut k);
    show("before", &rows);
    assert_eq!(rows.len(), 5, "four runs and the Restore row");
    assert!(hint_of(&rows[1]).starts_with("1 file LOST (backup gone): fix it by hand"));
    for r in &rows[..4] {
        let Action::Detail(d) = k.activate(r) else {
            panic!("Enter shows the run")
        };
        for l in detail_text(&mut k, d)
            .lines()
            .filter(|l| l.starts_with(' ') || l.starts_with("files"))
        {
            eprintln!("detail: {l}");
        }
    }
    let bin = detect().unwrap();
    let t = Instant::now();
    let got = restore::at_start_with(&cli::Bin(bin), &|| 0);
    eprintln!("at start: {got:?} in {} ms", t.elapsed().as_millis());
    assert!(
        matches!(
            got,
            restore::Auto::Restored {
                runs: 4,
                errors: 1,
                lost: Some(1),
                ..
            }
        ),
        "{got:?}"
    );
    let mut k = live();
    let rows = restore_level(&mut k);
    show("after", &rows);
    assert_eq!(texts(&rows), ["run 2 · demo-web", "Restore 1 run"]);
    assert!(hint_of(&rows[0]).starts_with("1 file LOST (backup gone): fix it by hand"));
    assert!(!hint_of(&rows[0]).contains("could not be put back"));
}

/// Issei 1.7.0 on five crashed runs, one per outcome: `demo-pay`
/// (resolved), `demo-ro` (its dir `chmod 555`: error), `demo-shop`
/// (put back), `demo-web` (backup deleted: lost), `demo-new` (no
/// original: deleted). The restore at start counts each outcome and notes
/// nothing; a new source then reads why from the dry run alone. Prints
/// counts, names and the scratch paths, never a value.
#[test]
#[ignore]
fn issei_live_scratch_restore_outcomes() {
    let restore_level = |k: &mut IsseiSource| {
        let run = live_level(k, &[2]);
        let i = texts(&run)
            .iter()
            .position(|t| t == "Restore after a crash")
            .unwrap();
        live_level(k, &[2, i])
    };
    let show = |what: &str, rows: &[Row]| {
        for r in rows {
            eprintln!(
                "{what}: {} · {} [{}]",
                texts(std::slice::from_ref(r))[0],
                hint_of(r),
                tag_of(r)
            );
        }
    };
    let mut k = live();
    let rows = restore_level(&mut k);
    show("before", &rows);
    assert_eq!(rows.len(), 6, "five runs and the Restore row");
    let bin = detect().unwrap();
    let t = Instant::now();
    let got = restore::at_start_with(&cli::Bin(bin), &|| 0);
    eprintln!("at start: {got:?} in {} ms", t.elapsed().as_millis());
    assert!(
        matches!(
            got,
            restore::Auto::Restored {
                runs: 5,
                errors: 2,
                lost: Some(1),
                told: true,
                ..
            }
        ),
        "{got:?}"
    );
    assert!(restore::noted().is_empty());
    let mut k = live();
    let rows = restore_level(&mut k);
    show("after", &rows);
    assert_eq!(
        texts(&rows),
        ["run 2 · demo-ro", "run 4 · demo-web", "Restore 2 runs"]
    );
    assert!(
        hint_of(&rows[0])
            .starts_with("last restore failed: Permission denied: fix it, then restore again"),
        "{}",
        hint_of(&rows[0])
    );
    assert!(hint_of(&rows[1]).starts_with("1 file LOST (backup gone): fix it by hand"));
    let Action::Detail(d) = k.activate(&rows[0]) else {
        panic!("Enter shows the run")
    };
    for l in detail_text(&mut k, d).lines() {
        eprintln!("detail: {l}");
    }
}

fn status_soon_long(k: &mut IsseiSource) -> Option<String> {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(30) {
        if let Some(s) = k.take_status() {
            return Some(s);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

/// The daemon's SIGTERM with a launch running: run as a child of this
/// test binary (`issei_live_scratch_sigterm` starts it), it installs the
/// handler, launches `demo-shop` and says `READY` once all is up; the
/// parent then SIGTERMs it.
#[test]
#[ignore]
fn issei_live_sigterm_child() {
    if std::env::var_os("PLUCK_LIVE_REAL_TOOLS").is_none() {
        eprintln!("skipped: drives the user's real tools; set PLUCK_LIVE_REAL_TOOLS=1 to run it");
        return;
    }
    if std::env::var("PLUCK_ISSEI_TERM_CHILD").is_err() {
        return;
    }
    let mut k = live();
    launch::install_term_handler();
    let run = live_level(&mut k, &[2]);
    let shop = texts(&run).iter().position(|t| t == "demo-shop").unwrap();
    let launches = live_level(&mut k, &[2, shop]);
    let id = start(&mut k, &launches[0]).unwrap();
    let t = Instant::now();
    while !view_text(&k, id).contains("all up") && t.elapsed() < Duration::from_secs(30) {
        std::thread::sleep(Duration::from_millis(20));
    }
    println!("READY");
    use std::io::Write;
    let _ = std::io::stdout().flush();
    std::thread::sleep(Duration::from_secs(60));
}

/// SIGTERM to a process with a launch running (what launchd does to the
/// daemon): the launch is down and the `.env` back before it exits.
/// `PLUCK_ISSEI_ENV`: the fake app's `.env`, whose original content is
/// `ORIGINAL_ENV=keep-me`.
#[test]
#[ignore]
fn issei_live_scratch_sigterm() {
    let env_file = std::env::var("PLUCK_ISSEI_ENV").expect("PLUCK_ISSEI_ENV: the app's .env");
    let original = std::fs::read_to_string(&env_file).unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "sources::issei::tests::issei_live_sigterm_child",
            "--ignored",
            "--exact",
            "--nocapture",
        ])
        .env("PLUCK_ISSEI_TERM_CHILD", "1")
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = std::io::BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    let t = Instant::now();
    loop {
        line.clear();
        use std::io::BufRead;
        if out.read_line(&mut line).unwrap_or(0) == 0 || line.contains("READY") {
            break;
        }
        assert!(t.elapsed() < Duration::from_secs(60));
    }
    assert!(line.contains("READY"), "the child's launch came up");
    let swapped = std::fs::read_to_string(&env_file).unwrap() != original;
    eprintln!(".env replaced while up: {swapped}");
    let sent = Instant::now();
    crate::command::terminate(child.id());
    let st = child.wait().unwrap();
    eprintln!("child ended in {} ms: {st:?}", sent.elapsed().as_millis());
    let back = std::fs::read_to_string(&env_file).unwrap() == original;
    let bak = Path::new(&env_file)
        .with_file_name(".env.issei.bak")
        .exists();
    let free = std::net::TcpStream::connect("127.0.0.1:4517").is_err();
    eprintln!(".env restored: {back}; .env.issei.bak left: {bak}; port free: {free}");
    assert!(back && !bak && free);
}

/// Whether `v` is a scratch path (under the temp dir).
fn scratch(v: &str) -> bool {
    let tmp = std::env::temp_dir().to_string_lossy().into_owned();
    v.starts_with(&tmp) || v.starts_with("/tmp/") || v.starts_with("/private/var/folders/")
}

/// A `.env` as key → value (never printed).
fn env_map(p: &Path) -> HashMap<String, String> {
    std::fs::read_to_string(p)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect()
}

/// The real `ply`, every call recorded; `twist` swaps the value of one
/// of `close-pane`'s flags (a deliberate mismatch, for the live test).
struct LivePly {
    bin: Bin,
    calls: Mutex<Vec<Vec<String>>>,
    twist: Mutex<Option<(&'static str, String)>>,
}

impl LivePly {
    fn args(&self, args: &[String]) -> Vec<String> {
        let mut a = args.to_vec();
        if a.first().is_some_and(|c| c == "close-pane")
            && let Some((flag, v)) = self.twist.lock().unwrap().clone()
            && let Some(i) = a.iter().position(|x| x == flag)
            && i + 1 < a.len()
        {
            a[i + 1] = v;
        }
        self.calls.lock().unwrap().push(a.clone());
        a
    }

    /// The `close-pane` calls so far, as sent.
    fn closes(&self) -> Vec<Vec<String>> {
        let calls = self.calls.lock().unwrap();
        calls
            .iter()
            .filter(|c| c[0] == "close-pane")
            .cloned()
            .collect()
    }
}

impl Runner for LivePly {
    fn run(
        &self,
        args: &[String],
        timeout: Duration,
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> (Option<i32>, Result<Output, Failure>) {
        let a = self.args(args);
        self.bin.run(&a, timeout, cancel)
    }

    fn run_env(
        &self,
        args: &[String],
        env: &[(String, String)],
        timeout: Duration,
    ) -> (Option<i32>, Result<Output, Failure>) {
        let a = self.args(args);
        self.bin.run_env(&a, env, timeout)
    }
}

/// 3.16.0, live: the project `demo` launched in a new tab of a scratch Ply
/// (`ply run`, the first time a new session, then a tab of it), once per
/// env policy (`Ctrl+p`): its `.env` merged as the policy says while it
/// runs; the restore at start leaving it alone (its owner, the issei in
/// the pane, is alive); on Ply 2.8.0 (3.16.1) a `close-pane` naming
/// another session, then another title, closing nothing and said as
/// such; `Ctrl+k`'s `ply close-pane --session --title` (SIGHUP) putting
/// the `.env` back byte for byte; the held tab closed. Then Kludge's picker
/// opens `/bin/echo` (standing in for `kludge`) at a file in a new tab.
///
/// Refused unless HOME, ISSEI_HOME, XDG_RUNTIME_DIR and PLY_STATE_DIR are
/// all under `PLUCK_LIVE_SCRATCH` (a dir under the temp dir) and
/// PLUCK_PLY_NO_WINDOW=1. The test's first `ply` starts the scratch plyd
/// under that env (a pane gets the daemon's environment and the caller's
/// PATH), and `ScratchPly` stops it with `ply daemon stop --force` under
/// exactly that env when the test ends, passed or failed (3.16.1).
/// `PLUCK_LIVE_ENV`: the
/// project's `.env` (fake values: `PORT`, `FAKE_MODE=project-own`,
/// `PROJECT_ONLY=keepme`, a blank `FAKE_TOKEN`; Issei holds `FAKE_MODE=
/// from-issei` and `FAKE_TOKEN=fake-tok-1`); `PLUCK_LIVE_ORIGINAL`: a
/// copy of it.
#[test]
#[ignore]
fn ply_live_scratch_launch_in_a_tab_each_policy_and_close_pane() {
    let scratch_root = PathBuf::from(std::env::var("PLUCK_LIVE_SCRATCH").unwrap_or_default());
    assert!(
        scratch(&scratch_root.to_string_lossy()),
        "PLUCK_LIVE_SCRATCH must be a scratch dir"
    );
    for v in ["HOME", "ISSEI_HOME", "XDG_RUNTIME_DIR", "PLY_STATE_DIR"] {
        let got = std::env::var(v).unwrap_or_default();
        assert!(
            scratch(&got) && Path::new(&got).starts_with(&scratch_root),
            "{v} must be under PLUCK_LIVE_SCRATCH"
        );
    }
    assert_eq!(
        std::env::var("PLUCK_PLY_NO_WINDOW").as_deref(),
        Ok("1"),
        "no window: one would attach to the user's own Ply"
    );
    let ply_bin = crate::terminal::Installed::detect().ply.expect("ply");
    // Before any `ply` call: whatever happens next, the scratch plyd is
    // stopped on the way out, and only it.
    let daemon = crate::ply::tests::ScratchPly::from_env(ply_bin.clone(), &scratch_root);
    eprintln!(
        "scratch plyd socket under PLUCK_LIVE_SCRATCH: {}",
        daemon.socket().starts_with(&scratch_root)
    );
    let env_file = PathBuf::from(std::env::var("PLUCK_LIVE_ENV").unwrap());
    let original = std::fs::read(std::env::var("PLUCK_LIVE_ORIGINAL").unwrap()).unwrap();
    assert!(scratch(&env_file.to_string_lossy()));
    assert_eq!(
        std::fs::read(&env_file).unwrap(),
        original,
        "starts as it was"
    );
    let mut k = live();
    let lply = Arc::new(LivePly {
        bin: Bin(ply_bin.clone()),
        calls: Mutex::new(Vec::new()),
        twist: Mutex::new(None),
    });
    k.ply = Some(lply.clone());
    let w = waker();
    let wait =
        |what: &str, secs: u64, k: &mut IsseiSource, ok: &dyn Fn(&mut IsseiSource) -> bool| {
            let t = Instant::now();
            while !ok(k) {
                assert!(t.elapsed() < Duration::from_secs(secs), "{what}");
                k.visit(&[2], "", &waker());
                std::thread::sleep(Duration::from_millis(20));
            }
            eprintln!("{what}: {} ms", t.elapsed().as_millis());
        };
    let launches = live_level(&mut k, &[2]);
    wait("ply's version", 5, &mut k, &|k| {
        k.ply_probe.runs() == Some(true)
    });
    let checks = k
        .ply_probe
        .version()
        .flatten()
        .is_some_and(|v| v >= crate::ply::CHECKS);
    eprintln!(
        "ply {:?}: checked close-pane {checks}",
        k.ply_probe.version().flatten()
    );
    print_rows("demo", &launches[..1]);
    // demo's Run row (3.24.0): Enter opens its launch's picker.
    let Action::Issei(Op::Launch { row, test: false }) = k.activate(&launches[0]) else {
        panic!("Enter launches the row")
    };
    // 3.49.0: the picker set up directly (Enter goes to session `issei`).
    let n = k.launch_node(k.launch_item(row, false).unwrap());
    let key = row_key(&k.nodes[n].item).unwrap();
    let pick = [2, PICK];
    for (i, policy) in ["replace", "issei-wins", "project-wins"].iter().enumerate() {
        while k.policy_once.get(&key).map(String::as_str) != Some(*policy) {
            k.cycle_policy(row as u64);
        }
        k.set_picker(n);
        let rows = live_level(&mut k, &pick);
        print_rows("where", &rows);
        let row = if i == 0 {
            rows.iter()
                .find(|r| texts(std::slice::from_ref(r))[0].starts_with("New terminal session"))
        } else {
            rows.iter()
                .find(|r| texts(std::slice::from_ref(r))[0].contains(" · idle"))
        }
        .expect("the place");
        let Action::Issei(Op::RunIn(p)) = k.activate(row) else {
            panic!()
        };
        assert_eq!(k.run_in(p, &w), RunIn::Started);
        let said = status_with(&mut k, "running in Ply");
        eprintln!("{policy}: {said}");
        let t = Instant::now();
        while std::fs::read(&env_file).unwrap_or_default() == original {
            assert!(t.elapsed() < Duration::from_secs(20), "the .env is written");
            std::thread::sleep(Duration::from_millis(50));
        }
        // Issei writes the file before it starts the app: give it a moment.
        std::thread::sleep(Duration::from_millis(500));
        let m = env_map(&env_file);
        let has = |key: &str, v: &str| m.get(key).map(String::as_str) == Some(v);
        let ok = match *policy {
            "replace" => !m.contains_key("PROJECT_ONLY") && has("FAKE_MODE", "from-issei"),
            "issei-wins" => has("PROJECT_ONLY", "keepme") && has("FAKE_MODE", "from-issei"),
            _ => {
                has("PROJECT_ONLY", "keepme")
                    && has("FAKE_MODE", "project-own")
                    && has("FAKE_TOKEN", "fake-tok-1")
            }
        };
        let mut keys: Vec<&String> = m.keys().collect();
        keys.sort();
        eprintln!("{policy}: running, .env keys {keys:?}, values as the policy says: {ok}");
        assert!(ok, "{policy}: the merged .env");
        if i == 0 {
            let got = restore::at_start_with(&Bin(detect().unwrap()), &|| 0);
            eprintln!("restore at start beside it: {got:?}");
            assert!(matches!(got, restore::Auto::Nothing { .. }), "{got:?}");
            assert_ne!(
                std::fs::read(&env_file).unwrap(),
                original,
                "the restore left the running launch's .env alone"
            );
        }
        let id = PLY_ID | (k.ply_runs.len() - 1) as u64;
        let top = live_level(&mut k, &[2]);
        print_rows("run", &top[..1]);
        assert!(tag_of(&top[0]).starts_with("running "));
        let run = k.ply_runs.last().unwrap().clone();
        if i == 0 && checks {
            // Ply 2.8.0 checks the pane itself: past Pluck's `ls`, a
            // `close-pane` naming another session or title (what a pane
            // that changed hands looks like) closes nothing.
            for (flag, wrong) in [("--session", "not-this-one"), ("--title", "someone else's")] {
                *lply.twist.lock().unwrap() = Some((flag, wrong.into()));
                let t = Instant::now();
                let said =
                    crate::ply::close(&*lply, "live", &run.session, run.pane, &run.title, true);
                *lply.twist.lock().unwrap() = None;
                eprintln!("mismatched {flag}: {said} ({} ms)", t.elapsed().as_millis());
                assert_eq!(
                    said,
                    format!(
                        "{}: that tab is no longer Pluck's launch; nothing closed",
                        run.title
                    )
                );
                std::thread::sleep(Duration::from_millis(300));
                let still = crate::ply::list(&*lply, "live").unwrap();
                assert!(
                    matches!(
                        crate::ply::pane_state(&still, &run.session, run.pane, &run.title),
                        crate::ply::PaneState::Running { .. }
                    ),
                    "nothing closed"
                );
                assert_ne!(std::fs::read(&env_file).unwrap(), original, "still running");
            }
        }
        assert_eq!(k.stop(id, &w).as_deref(), Some("stopping…"));
        eprintln!("{policy}: {}", status_with(&mut k, "SIGHUP"));
        let closed = lply.closes().pop().expect("a close-pane");
        assert_eq!(
            closed,
            crate::ply::close_args(&run.session, run.pane, &run.title, checks),
            "checked from 2.8.0"
        );
        eprintln!(
            "{policy}: close-pane {} --session {} --title {:?}",
            run.pane, run.session, run.title
        );
        let t = Instant::now();
        while std::fs::read(&env_file).unwrap_or_default() != original {
            assert!(
                t.elapsed() < Duration::from_secs(20),
                "the .env is put back"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        eprintln!(
            "{policy}: .env back byte for byte {} ms after close-pane",
            t.elapsed().as_millis()
        );
        wait("the row ends", 15, &mut k, &|k| {
            !k.ply_runs.last().unwrap().running()
        });
        let top = live_level(&mut k, &[2]);
        print_rows("run", &top[..1]);
        // Held by `--keep` (issei exited), or gone: either way, ended.
        if matches!(
            k.ply_runs.last().unwrap().state,
            crate::ply::PaneState::Held { .. }
        ) {
            k.stop(id, &w);
            eprintln!("{policy}: {}", status_with(&mut k, "tab closed"));
        }
    }
    assert_eq!(std::fs::read(&env_file).unwrap(), original);
    // Kludge's picker: `/bin/echo` stands in for `kludge`, at a file.
    let (mut kl, _) = crate::sources::kludge::tests::fake();
    kl.ply = Some(lply.clone());
    let root = env_file.parent().unwrap().to_string_lossy().into_owned();
    kl.set_picker(
        vec!["/bin/echo".into(), format!("{root}/server.js:1")],
        Some(root.clone()),
    );
    let kpick = [3, 0, crate::sources::kludge::PICK];
    let t = Instant::now();
    let rows = loop {
        kl.visit(&kpick, "", &waker());
        let rows = kl.rows_at(&kpick, 0, "");
        if rows
            .iter()
            .any(|r| matches!(r, Row::Node { dim: false, .. }))
        {
            break rows;
        }
        assert!(t.elapsed() < Duration::from_secs(5), "Kludge's picker");
        std::thread::sleep(Duration::from_millis(20));
    };
    print_rows("kludge where", &rows);
    let Action::Kludge(crate::sources::kludge::Op::RunIn(p)) = kl.activate(&rows[0]) else {
        panic!()
    };
    assert!(kl.run_in(p, &waker()));
    let t = Instant::now();
    let said = loop {
        if let Some(s) = kl.take_status()
            && s.contains("in Ply")
            && !s.contains("opening")
        {
            break s;
        }
        assert!(t.elapsed() < Duration::from_secs(5), "Kludge's run");
        std::thread::sleep(Duration::from_millis(20));
    };
    eprintln!("kludge: {said}");
    assert!(said.contains("open in Ply"), "{said}");
}

/// 3.17.1: Ply 3.0.x with its saved state locked still lists the places,
/// each saying it is locked and what unlocks it (Pluck never runs it).
#[test]
fn a_locked_ply_still_lists_the_places_and_says_what_unlocks_it() {
    let mut fake = crate::ply::tests::FakePly::new("ply 3.0.2\n", PLY_LS);
    fake.store_status = Some(include_str!("../testdata/ply-3.0-store-status-locked.json"));
    let (mut k, _f, ply) = with_fake_ply("issei 1.5.0\n", fake);
    let n = shop_launch(&mut k, false);
    k.set_picker(n);
    let rows = level(&mut k, &[2, PICK]);
    assert_eq!(texts(&rows)[0], "demo · new pane here");
    for r in &rows {
        let Row::Node { hint, .. } = r else { panic!() };
        assert!(
            hint.starts_with("Ply's saved state is locked: run `ply store unlock`"),
            "{hint}"
        );
    }
    assert!(
        ply.calls()
            .iter()
            .all(|c| c[0] != "store" || c[..] == ["store", "status", "--json"]),
        "read-only"
    );
}

/// 3.17.1: Issei 2.0.2's Keychain refusals and 2.0.3's store in use are
/// each level's hint (the line; in use with "try again in a moment"),
/// never a bare failure or an empty list.
#[test]
fn issei_2_0_2_keychain_lines_and_a_store_in_use_are_each_levels_hint() {
    let busy = include_str!("../testdata/issei-2.0.3-in-use-stderr.txt");
    for (said, want) in [
        (
            include_str!("../testdata/issei-2.0.2-not-allowed-stderr.txt"),
            None,
        ),
        (
            include_str!("../testdata/issei-2.0.2-keychain-locked-stderr.txt"),
            None,
        ),
        (
            include_str!("../testdata/issei-2.0.2-key-unreadable-stderr.txt"),
            None,
        ),
        (
            busy,
            Some(format!("{} (try again in a moment)", busy.trim())),
        ),
    ] {
        let (mut k, f) = fake_with(false, "issei 2.0.5\n");
        *f.broken.lock().unwrap() = Some(said);
        let want = want.unwrap_or_else(|| said.trim_end().to_string());
        for p in [[0], [1], [2], [3], [4]] {
            let rows = level(&mut k, &p);
            assert_eq!(texts(&rows), [format!("({want})")], "{p:?}");
        }
        assert!(
            !f.calls.lock().unwrap().iter().any(|c| c
                .iter()
                .any(|a| a == "unlock" || a == "--apply" || a == "recover" || a == "import")),
            "Pluck never unlocks, recovers, imports or applies"
        );
    }
}

/// 3.17.4, Issei 2.0.7: the `.env` refusals arrive as `fail` events and
/// are the run's error, whole (they name both files and what to do).
#[test]
fn issei_2_0_7_env_refusals_are_the_runs_error_in_full() {
    for (fixture, reason) in [
        (
            FAIL_HELD,
            "/Users/me/src/demo-shop/api/.env: a launch of demo-shop (run 41, issei pid 52310) \
             still holds it and /Users/me/src/demo-shop/api/.env.issei.bak is its original; stop \
             that launch first",
        ),
        (
            FAIL_UNCLAIMED,
            "/Users/me/src/demo-shop/api/.env.issei.bak already exists and no open run in \
             issei's journal claims it, so which file is the original is not known; keep the \
             original as /Users/me/src/demo-shop/api/.env, remove the other, and launch again",
        ),
        (
            FAIL_PUTBACK,
            "/Users/me/src/demo-shop/api/.env: the backup run 41 left \
             (/Users/me/src/demo-shop/api/.env.issei.bak) could not be put back first: \
             Permission denied (os error 13)",
        ),
    ] {
        let (mut k, f) = fake();
        *f.scripted.lock().unwrap() = Some((fixture, ""));
        let launches = [shop(&mut k)];
        let id = start(&mut k, &launches[0]).unwrap();
        let status = status_soon(&mut k).unwrap();
        assert_eq!(
            status,
            format!("issei launch demo-shop --env local --mode run: fail demo-api: {reason}")
        );
        let v = view_text(&k, id);
        assert!(v.contains(&format!("fail demo-api: {reason}")), "{v}");
        assert!(
            !v.contains("Ctrl+Enter launches with --force"),
            "a refusal, not a warning"
        );
        let row = shop(&mut k);
        assert_eq!(tag_of(&row), "local · failed");
    }
}

/// 3.17.4, Issei 2.0.7: the new pre-flight warning (a Python app with no
/// virtualenv) shows, and the warnings' offer to start anyway follows.
/// 3.49.0: only an Issei that refuses on warnings despite `--force` gets
/// there (none does: the fake below is told to); the offer is kept for it.
#[test]
fn issei_2_0_7_a_missing_venv_warns_and_offers_ctrl_enter_with_force() {
    let (mut k, f) = fake();
    *f.scripted.lock().unwrap() = Some((PREFLIGHT_VENV, LAUNCH_WARN_ERR));
    let launches = [shop(&mut k)];
    let id = start(&mut k, &launches[0]).unwrap();
    let status = status_soon(&mut k).unwrap();
    assert_eq!(
        status,
        "issei launch demo-shop --env local --mode run: pre-flight warnings; Ctrl+Enter launches \
         with --force"
    );
    let v = view_text(&k, id);
    assert!(
        v.contains(
            "warn   demo-py  python app: no .venv (or venv) found in the app's dir or the project \
             root, so its packages will not be found; run `uv sync` (or create one)"
        ),
        "{v}"
    );
    assert_eq!(k.detail_keys(id), ["Ctrl+Enter launch with --force"]);
    let n = id as usize & !(RUN_ID as usize);
    assert_eq!(k.ctrl_enter(id), Some(Op::Force(n)));
    // Started anyway: --force, and it runs.
    k.start_run(n, true, &waker()).unwrap();
    let t = Instant::now();
    while !view_text(&k, id).contains("all up") && t.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(called(
        &f,
        &[
            "launch",
            "demo-shop",
            "--env",
            "local",
            "--mode",
            "run",
            "--force",
            "--json"
        ]
    ));
    k.stop(id, &waker());
    status_soon(&mut k);
}

/// The run view's spans of `id`: (text, dim).
fn view_spans(k: &IsseiSource, id: u64) -> Vec<(String, bool)> {
    match k.detail(id).map(|d| d.body) {
        Some(Body::Rich { spans, .. }) => spans.into_iter().map(|s| (s.text, s.dim)).collect(),
        _ => Vec::new(),
    }
}

/// 3.18.0, Issei 2.1.0: a launch past pre-flight with `info` lines (the
/// venv each app runs in) is not offered `--force`; the plan names each
/// venv; an app that exits on an import error says why, whole, in the
/// view and the footer.
#[test]
fn issei_2_1_info_lines_are_dim_and_an_import_error_is_the_runs_error_in_full() {
    let (mut k, f) = fake();
    *f.scripted.lock().unwrap() = Some((IMPORT_FAIL, ""));
    let launches = [shop(&mut k)];
    let id = start(&mut k, &launches[0]).unwrap();
    let status = status_soon(&mut k).unwrap();
    let reason = "service exited (code 1); python could not import a package \
                  (ModuleNotFoundError: No module named 'fastapi'): venv ~/src/demo-py/.venv \
                  (found in ~/src/demo-py); python resolves to ~/src/demo-py/.venv/bin/python; \
                  install into that venv (uv sync, or pip install into it) or name the right \
                  one: issei app set demo-py api --venv <path> (pyproject: [tool.issei] venv = \
                  \"<path>\")";
    assert_eq!(
        status,
        format!("issei launch demo-shop --env local --mode run: fail api: {reason}")
    );
    let spans = view_spans(&k, id);
    let span = |start: &str| spans.iter().find(|(t, _)| t.starts_with(start)).cloned();
    assert_eq!(
        span("info   api"),
        Some((
            "info   api  venv: ~/src/demo-py/.venv (found in ~/src/demo-py)\n".into(),
            true
        ))
    );
    assert_eq!(
        span("api     venv"),
        Some((
            "api     venv ~/src/demo-py/.venv (found in ~/src/demo-py)\n".into(),
            true
        ))
    );
    assert_eq!(
        span("worker  venv"),
        Some((
            "worker  venv ~/src/demo-py/venvs/worker (set) · via activate\n".into(),
            true
        ))
    );
    assert_eq!(span("web     venv"), None, "not a Python app");
    // Every word of the reason, a `; ` part a line (the view wraps each).
    let (fail, dim) = span("fail api").unwrap();
    assert!(!dim);
    assert_eq!(
        fail.replace(parse::FAIL_MORE, "; "),
        format!("fail api: {reason}\n")
    );
    assert_eq!(fail.lines().count(), 4, "{fail}");
    let v = view_text(&k, id);
    assert!(!v.contains("Ctrl+Enter launches with --force"), "{v}");
    assert_eq!(
        k.ctrl_enter(id),
        Some(Op::Run(id as usize & !(RUN_ID as usize)))
    );
    assert_eq!(tag_of(&shop(&mut k)), "local · failed");
}

/// 3.18.0, Issei 2.1.0: the forced launch's plan says `venv none` for a
/// Python app with no venv. 3.49.0: that is the first launch (Pluck
/// always passes `--force`); the no-venv warning never stops it.
#[test]
fn issei_2_1_the_no_venv_warning_shows_whole_and_a_forced_plan_says_venv_none() {
    let (mut k, f) = fake();
    *f.scripted.lock().unwrap() = Some((NO_VENV_WARN, LAUNCH_WARN_ERR));
    *f.forced.lock().unwrap() = Some(FORCED_21);
    let launches = [shop(&mut k)];
    let id = start(&mut k, &launches[0]).unwrap();
    status_soon(&mut k).unwrap();
    assert!(!view_text(&k, id).contains("Ctrl+Enter"));
    assert_eq!(
        calls(&f).iter().filter(|c| c[0] == "launch").count(),
        1,
        "one launch, no second step"
    );
    assert!(called(
        &f,
        &[
            "launch",
            "demo-shop",
            "--env",
            "local",
            "--mode",
            "run",
            "--force",
            "--json"
        ]
    ));
    let v = view_text(&k, id);
    assert!(
        v.contains(
            "starting  api:4518  worker  web:4519\napi     venv none\nworker  venv \
             ~/src/demo-py/venvs/worker (set) · via activate\napi     started"
        ),
        "{v}"
    );
}

/// 3.18.0, Issei 2.1.0: a venv setting that is not a venv is a pre-flight
/// error (no `--force` offer); a level this Pluck does not know is shown
/// dim and refuses nothing.
#[test]
fn issei_2_1_a_bad_venv_is_an_error_and_an_unknown_level_refuses_nothing() {
    let (mut k, f) = fake();
    *f.scripted.lock().unwrap() = Some((BAD_VENV, PREFLIGHT_FAILED));
    let launches = [shop(&mut k)];
    let id = start(&mut k, &launches[0]).unwrap();
    let status = status_soon(&mut k).unwrap();
    assert_eq!(
        status,
        "issei launch demo-shop --env local --mode run: pre-flight failed"
    );
    let spans = view_spans(&k, id);
    assert!(
        spans.contains(&(
            "error  worker  venv: ~/src/demo-py/venvs/nope (set) is not a venv: no bin/activate \
             or bin/python there; fix the app's venv setting (issei app set … --venv <path>, or \
             --venv auto to look again)\n"
                .into(),
            false
        )),
        "{spans:?}"
    );
    assert!(!view_text(&k, id).contains("--force"));
    assert_ne!(
        k.ctrl_enter(id),
        Some(Op::Force(id as usize & !(RUN_ID as usize)))
    );

    let (mut k, f) = fake();
    *f.scripted.lock().unwrap() = Some((UNKNOWN_LEVEL, ""));
    let launches = [shop(&mut k)];
    let id = start(&mut k, &launches[0]).unwrap();
    let status = status_soon(&mut k).unwrap();
    assert!(!status.contains("--force"), "{status}");
    let spans = view_spans(&k, id);
    assert!(spans.contains(&(
        "debug  api  a level this Pluck does not know yet\n".into(),
        true
    )));
    assert!(!view_text(&k, id).contains("--force"));
}

/// 3.18.0, Issei 2.1.0: `list --json` gives each app its venv setting,
/// read-only in its details with the command that changes it; before
/// 2.1.0 there is none.
#[test]
fn issei_2_1_an_apps_venv_setting_reads_in_its_details() {
    let (mut k, _f) = fake_with(false, "issei 2.1.0\n");
    let apps = level(&mut k, &[0, 0]);
    assert_eq!(texts(&apps), ["api", "worker", "web"]);
    for (i, venv, activate) in [
        (
            0,
            "auto (looked for from the command's dir up to the project root)",
            "no (bin/activate only for a venv without pyvenv.cfg)",
        ),
        (
            1,
            "~/src/demo-py/venvs/worker (set)",
            "yes (always through its bin/activate)",
        ),
        (
            2,
            "off (none, and no warning for it)",
            "no (bin/activate only for a venv without pyvenv.cfg)",
        ),
    ] {
        let app = level(&mut k, &[0, 0, i]);
        assert_eq!(texts(&app)[0], "Details");
        assert_eq!(hint_of(&app[0]), "kind, dirs, ports, commands, venv");
        assert_eq!(
            k.activate(&app[0]),
            Action::Detail(id_of(&app[0])),
            "read-only: its details"
        );
        let name = ["api", "worker", "web"][i];
        let d = detail_text(&mut k, id_of(&app[0]));
        assert!(
            d.ends_with(&format!(
                "venv        {venv}\nactivate    {activate}\n            change it: issei app \
                 set demo-py {name} --venv <path> (or auto, off; --venv-activate on|off)\n"
            )),
            "{d}"
        );
    }
    // 1.8.0: no venv.
    let (mut k, _f) = fake_with(false, "issei 1.8.0\n");
    level(&mut k, &[0, 0]);
    let app = level(&mut k, &[0, 0, 0]);
    assert_eq!(hint_of(&app[0]), "kind, dirs, ports, commands");
    assert!(!detail_text(&mut k, id_of(&app[0])).contains("venv"));
}

/// Enter on demo-shop's Run row (3.49.0): its launch in session `issei`,
/// tab `run - demo-shop`, tracked on the row; that Run row.
fn launched_in_ply(k: &mut IsseiSource) -> Row {
    let row = shop(k);
    let Action::Issei(Op::Launch {
        row: r,
        test: false,
    }) = k.activate(&row)
    else {
        panic!("Enter launches the row")
    };
    assert_eq!(k.launch_row(r, false, &waker()), RowLaunch::InPly);
    status_with(k, "running in Ply");
    let row = shop(k);
    assert_eq!(texts(std::slice::from_ref(&row))[0], "demo-shop");
    assert!(
        tag_of(&row).starts_with("local · run: "),
        "{}",
        tag_of(&row)
    );
    row
}

/// 3.17.4, Ply 3.2.0: `Ctrl+g` on a running launch goes to its pane
/// (`ply focus-pane`). 3.49.0: so does Enter on its Run row: one copy,
/// nothing started again, the footer says so; the picker (reached
/// directly) still offers going to it first.
#[test]
fn with_ply_3_2_ctrl_g_and_the_picker_go_to_the_running_one() {
    let (mut k, _f, ply) = with_ply("issei 1.5.0\n", "ply 3.2.0\n", PLY_LS);
    let row = launched_in_ply(&mut k);
    let id = id_of(&row);
    assert_eq!(
        k.keys(&row)[..3],
        ["Enter go to it", "Shift+Enter debug", "Ctrl+k stop"]
    );
    let Some(Op::Show(tab)) = k.ctrl_o(id) else {
        panic!("Ctrl+o: its tab's details")
    };
    assert_eq!(
        k.detail_keys(tab),
        ["Ctrl+g go to it", "Ctrl+k stop (SIGHUP)"]
    );
    let (t, _) = k.detail(tab).unwrap().body.copy_text().unwrap();
    assert!(t.contains("Ctrl+g goes to it"), "{t}");
    assert_eq!(
        k.focus(id, &waker()).as_deref(),
        Some("run - demo-shop: going to it in Ply…")
    );
    assert_eq!(
        status_with(&mut k, "in Ply demo"),
        "run - demo-shop: in Ply demo · tab 2 · pane 1"
    );
    let want = crate::ply::focus_args("demo", 1, "run - demo-shop");
    let focuses = || {
        ply.calls()
            .into_iter()
            .filter(|c| c[0] == "focus-pane")
            .collect::<Vec<_>>()
    };
    assert_eq!(focuses(), std::slice::from_ref(&want));
    // Enter on the row again: its tab, not a second copy.
    let runs = ply.calls().iter().filter(|c| c[0] == "run").count();
    let Action::Issei(Op::Launch {
        row: r,
        test: false,
    }) = k.activate(&row)
    else {
        panic!("Enter launches the row")
    };
    assert_eq!(k.launch_row(r, false, &waker()), RowLaunch::InPly);
    assert_eq!(
        status_with(&mut k, "went to its tab"),
        "run - demo-shop: running already; went to its tab (Ply demo · tab 2) · Ctrl+k stops it"
    );
    assert_eq!(focuses(), [want.clone(), want.clone()]);
    assert_eq!(
        ply.calls().iter().filter(|c| c[0] == "run").count(),
        runs,
        "nothing launched again"
    );
    // The same launch at the picker: going to it comes first, highlighted.
    let n = shop_launch(&mut k, false);
    k.set_picker(n);
    let pick = [2, PICK];
    let rows = level(&mut k, &pick);
    assert_eq!(
        texts(&rows),
        [
            "Go to the running one (demo · tab 2 · pane 1)",
            "demo · new pane here",
            "demo · new tab",
            "notes",
            "New terminal session demo-shop in ~/src/demo-shop",
            "Here in Pluck",
        ]
    );
    assert_eq!(k.take_preselect(&pick), Some(0));
    assert_eq!(k.keys(&rows[0]), ["Enter go to it"]);
    let Action::Issei(Op::RunIn(g)) = k.activate(&rows[0]) else {
        panic!("go to it")
    };
    let runs = ply.calls().iter().filter(|c| c[0] == "run").count();
    assert_eq!(k.run_in(g, &waker()), RunIn::Started, "out of the picker");
    status_with(&mut k, "in Ply demo · tab 2");
    assert_eq!(focuses(), [want.clone(), want.clone(), want]);
    assert_eq!(
        ply.calls().iter().filter(|c| c[0] == "run").count(),
        runs,
        "nothing launched again"
    );
    // Another launch (another title: its test) is not offered it.
    let other = shop_launch(&mut k, true);
    k.set_picker(other);
    let rows = level(&mut k, &pick);
    assert!(!texts(&rows)[0].starts_with("Go to"), "{:?}", texts(&rows));
}

/// 3.17.4: what Ply says when it does not go there is the row's detail;
/// a pane that is gone has ended.
#[test]
fn a_focus_pane_refusal_is_shown_and_a_gone_pane_ends_the_row() {
    let mut fake = crate::ply::tests::FakePly::new("ply 3.2.0\n", PLY_LS);
    fake.focus_err = Some(crate::ply::tests::FOCUS_OTHER_SESSION);
    let (mut k, _f, _ply) = with_fake_ply("issei 1.5.0\n", fake);
    let id = id_of(&launched_in_ply(&mut k));
    let Some(Op::Show(tab)) = k.ctrl_o(id) else {
        panic!("Ctrl+o: its tab's details")
    };
    k.focus(id, &waker());
    assert_eq!(
        status_with(&mut k, "did not go"),
        "run - demo-shop: Ply did not go to it: pane 1 is in session work, not demo"
    );
    let (t, _) = k.detail(tab).unwrap().body.copy_text().unwrap();
    assert!(
        t.contains("Ply did not go to it: pane 1 is in session work, not demo"),
        "{t}"
    );
    assert!(
        tag_of(&shop(&mut k)).starts_with("local · run: running "),
        "still runs"
    );
    // Gone: the row has nothing running any more (no history: the env
    // alone), and Enter runs again.
    let mut fake = crate::ply::tests::FakePly::new("ply 3.2.0\n", PLY_LS);
    fake.focus_err = Some(crate::ply::tests::FOCUS_GONE);
    let (mut k, _f, _ply) = with_fake_ply("issei 1.5.0\n", fake);
    let id = id_of(&launched_in_ply(&mut k));
    let Some(Op::Show(tab)) = k.ctrl_o(id) else {
        panic!("Ctrl+o: its tab's details")
    };
    k.focus(id, &waker());
    status_with(&mut k, "no such pane: 1");
    let row = shop(&mut k);
    assert_eq!(tag_of(&row), "local");
    assert_eq!(k.keys(&row)[0], "Enter run");
    let (t, _) = k.detail(tab).unwrap().body.copy_text().unwrap();
    assert!(
        t.contains("its tab is gone") && t.contains("no such pane: 1"),
        "{t}"
    );
    assert_eq!(
        k.focus(id, &waker()).as_deref(),
        Some("run - demo-shop: it has ended")
    );
}

/// Below Ply 3.2.0 nothing changes: no Ctrl+g, no "Go to" row, no
/// `focus-pane` sent.
#[test]
fn below_ply_3_2_there_is_no_going_to_the_running_one() {
    let (mut k, _f, ply) = with_ply("issei 1.5.0\n", "ply 3.1.0\n", PLY_LS);
    let row = launched_in_ply(&mut k);
    let id = id_of(&row);
    assert_eq!(
        k.keys(&row)[..3],
        ["Enter run", "Shift+Enter debug", "Ctrl+k stop"]
    );
    let Some(Op::Show(tab)) = k.ctrl_o(id) else {
        panic!("Ctrl+o: its tab's details")
    };
    assert_eq!(k.detail_keys(tab), ["Ctrl+k stop (SIGHUP)"]);
    let (t, _) = k.detail(tab).unwrap().body.copy_text().unwrap();
    assert!(!t.contains("Ctrl+g"), "{t}");
    assert_eq!(k.focus(id, &waker()), None);
    // 3.49.0: Enter on it again says it runs and starts nothing.
    let runs = ply.calls().iter().filter(|c| c[0] == "run").count();
    let Action::Issei(Op::Launch {
        row: r,
        test: false,
    }) = k.activate(&row)
    else {
        panic!("Enter launches the row")
    };
    assert_eq!(k.launch_row(r, false, &waker()), RowLaunch::Wait);
    assert_eq!(
        k.take_status().as_deref(),
        Some("run - demo-shop: running already (Ctrl+k stops it)")
    );
    assert_eq!(ply.calls().iter().filter(|c| c[0] == "run").count(), runs);
    let n = shop_launch(&mut k, false);
    k.set_picker(n);
    let rows = level(&mut k, &[2, PICK]);
    assert_eq!(texts(&rows)[0], "demo · new pane here");
    assert!(!ply.calls().iter().any(|c| c[0] == "focus-pane"));
}

/// 3.18.0, Ply 3.3.0: a launch's picker offers a new pane beside each of
/// the project's panes first (after going to the running one, when it
/// runs); Enter splits beside that pane, `--at-title` for the launch's
/// own; a floating pane gets a new tab, said; another session's pane is
/// said, and nothing else is tried.
#[test]
fn with_ply_3_3_a_launch_runs_beside_the_projects_pane_or_says_why_not() {
    let (mut k, _f, ply) = with_ply("issei 1.5.0\n", "ply 3.3.0\n", PLY_LS);
    let n = shop_launch(&mut k, false);
    k.set_picker(n);
    let pick = [2, PICK];
    let rows = level(&mut k, &pick);
    assert_eq!(
        texts(&rows),
        [
            "new pane next to demo · tab 1 · ~/src/demo-shop/api · idle",
            "new pane next to demo · tab 2 · ~/src/demo-shop · bash",
            "demo · new pane here",
            "demo · new tab",
            "notes",
            "New terminal session demo-shop in ~/src/demo-shop",
            "Here in Pluck",
        ]
    );
    assert_eq!(k.take_preselect(&pick), Some(0));
    let Action::Issei(Op::RunIn(p)) = k.activate(&rows[1]) else {
        panic!("a place")
    };
    assert_eq!(k.run_in(p, &waker()), RunIn::Started);
    assert_eq!(
        status_with(&mut k, "running in Ply"),
        "run - demo-shop: running in Ply demo · tab 2"
    );
    let run = ply.calls().into_iter().find(|c| c[0] == "run").unwrap();
    assert_eq!(
        run[..8],
        [
            "run",
            "demo",
            "--split",
            "right",
            "--at",
            "1",
            "--at-title",
            "run - demo-shop"
        ]
    );
    assert!(run.contains(&"--keep".to_string()));
    assert_eq!(
        k.places.get("issei:demo-shop").map(String::as_str),
        Some("ply-at:demo")
    );
    // It runs now: going to it first, then the panes.
    let n = shop_launch(&mut k, false);
    k.set_picker(n);
    let rows = level(&mut k, &pick);
    assert_eq!(
        texts(&rows)[..3],
        [
            "Go to the running one (demo · tab 2 · pane 1)",
            "new pane next to demo · tab 1 · ~/src/demo-shop/api · idle",
            "new pane next to demo · tab 2 · ~/src/demo-shop · bash",
        ]
    );
    assert_eq!(k.take_preselect(&pick), Some(0));
    // Ply's refusals: floating, a new tab said; another session's, said.
    for (err, want, tried) in [
        (
            "Error: run: pane 0 is floating; split a tiled pane\n",
            "run - demo-shop: running in Ply demo · tab 2 (pane 0 is floating, so a new tab)",
            2,
        ),
        (
            "Error: run: pane 0 is in session work, not demo\n",
            "Ply: run: pane 0 is in session work, not demo",
            1,
        ),
    ] {
        let fake = crate::ply::tests::FakePly::new("ply 3.3.0\n", PLY_LS);
        fake.at_errs.lock().unwrap().push(err);
        let (mut k, _f, ply) = with_fake_ply("issei 1.5.0\n", fake);
        let n = shop_launch(&mut k, false);
        k.set_picker(n);
        let rows = level(&mut k, &pick);
        let Action::Issei(Op::RunIn(p)) = k.activate(&rows[0]) else {
            panic!("a place")
        };
        assert_eq!(k.run_in(p, &waker()), RunIn::Started);
        let seen = if tried == 2 {
            "so a new tab"
        } else {
            "Ply: run"
        };
        assert_eq!(status_with(&mut k, seen), want);
        let runs: Vec<Vec<String>> = ply.calls().into_iter().filter(|c| c[0] == "run").collect();
        assert_eq!(runs.len(), tried, "{runs:?}");
        assert_eq!(
            runs[0][..6],
            ["run", "demo", "--split", "right", "--at", "0"]
        );
        assert!(
            !runs[0].contains(&"--at-title".to_string()),
            "an idle shell"
        );
        if tried == 2 {
            assert_eq!(runs[1][..3], ["run", "demo", "--tab"]);
        }
    }
}

/// The titles Issei gives its panes are ones `ply::pluck_named` knows,
/// so a new pane beside one checks its title (`--at-title`).
///
/// 3.49.0, the user's "name tabs as debug - appname/profilename, run-
/// appname/profile name": `run - <app>`, `test - <app>`, a profile by its
/// name, `<name> (profile)` when a project has that name; the env is not
/// in it (one tab per target).
#[test]
fn issei_titles_its_ply_panes_as_pluck_named_says() {
    let (mut k, _f) = fake();
    level(&mut k, &[2]);
    let profile = |name: &str, mode: &str| Item::Profile {
        name: name.into(),
        env: "prod".into(),
        saved: "dev".into(),
        mode: mode.into(),
        project: "demo-shop".into(),
    };
    for (item, want) in [
        (
            Item::Launch {
                slug: "demo-shop".into(),
                env: "local".into(),
                mode: "run".into(),
            },
            "run - demo-shop",
        ),
        (
            Item::Launch {
                slug: "demo-shop".into(),
                env: "qa".into(),
                mode: "test".into(),
            },
            "test - demo-shop",
        ),
        (profile("shop", ""), "run - shop"),
        (profile("shop", "test"), "test - shop"),
        (profile("demo-shop", ""), "run - demo-shop (profile)"),
        (
            Item::Sync {
                slug: "demo-shop".into(),
                app: "api".into(),
            },
            "sync - demo-shop/api",
        ),
    ] {
        let t = k.ply_title(&item).unwrap();
        assert_eq!(t, want);
        assert!(crate::ply::pluck_named(&t), "{t}");
    }
    assert!(crate::ply::pluck_named("issei"), "Open project runner");
}

// ───────── 3.19.0: Issei 2.2.0's Token level ─────────

const TOKEN_AT: usize = 6;

fn fake_22() -> (IsseiSource, Arc<Fake>) {
    fake_with(false, "issei 2.2.0\n")
}

/// The row of `rows` whose text is `t`.
fn row_named<'a>(rows: &'a [Row], t: &str) -> &'a Row {
    rows.iter()
        .find(|r| matches!(r, Row::Node { text, .. } if text == t))
        .unwrap_or_else(|| panic!("no row {t:?} in {:?}", texts(rows)))
}

/// Nothing secret in any call's argv, nor in what the log says of a
/// call (`cli::verb_of`: the log's words for it).
fn no_secret_in_argv(f: &Fake, secrets: &[&str]) {
    for c in calls(f) {
        for sec in secrets {
            assert!(!c.iter().any(|a| a.contains(sec)), "{sec:?} in argv {c:?}");
            assert!(!cli::verb_of(&c).contains(sec), "{sec:?} would be logged");
        }
    }
}

#[test]
fn below_issei_2_2_the_token_level_is_one_dim_row() {
    let (mut k, f) = fake_with(false, "issei 2.1.0\n");
    assert_eq!(texts(&level(&mut k, &[TOKEN_AT])), ["(needs Issei 2.2.0)"]);
    let rows = k.rows_at(&[TOKEN_AT], 0, "");
    assert_eq!(k.activate(&rows[0]), Action::Nothing);
    assert!(!calls(&f).iter().any(|c| c[0] == "token"), "never asked");
}

#[test]
fn the_token_level_says_where_it_came_from_and_refresh_fetches_a_new_one() {
    let (mut k, f) = fake_22();
    let rows = level(&mut k, &[TOKEN_AT]);
    assert_eq!(
        texts(&rows),
        [
            "token: cached, expires in 42m · auth.example.test",
            "Refresh",
            "Test",
            "Set Jira token",
            "Set client secret",
            "Clear…",
            "Settings",
            "Help"
        ]
    );
    assert!(called(&f, &["token", "--json"]));
    assert!(
        !calls(&f).iter().any(|c| c.iter().any(|a| a == "--print")),
        "never the bare token"
    );
    let status = id_of(&rows[0]);
    assert!(detail_text(&mut k, status).contains("endpoint    auth.example.test"));
    let refresh = row_named(&rows, "Refresh");
    let Action::Issei(Op::Run(n)) = k.activate(refresh) else {
        panic!("Refresh runs");
    };
    assert_eq!(k.keys(refresh), ["Enter refresh"]);
    assert_eq!(k.start_run(n, false, &waker()), None, "no run view");
    assert_eq!(k.take_status().as_deref(), Some("refreshing the token…"));
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("token: fetched, expires in 1h · auth.example.test")
    );
    assert!(called(&f, &["token", "--refresh", "--json"]));
    assert_eq!(
        texts(&k.rows_at(&[TOKEN_AT], 0, ""))[0],
        "token: fetched, expires in 1h · auth.example.test"
    );
}

#[test]
fn a_token_that_cannot_be_had_shows_the_line_issei_said() {
    let (mut k, f) = fake_22();
    *f.token_fail.lock().unwrap() = Some(NO_ENDPOINT);
    let rows = level(&mut k, &[TOKEN_AT]);
    assert_eq!(
        texts(&rows)[0],
        "issei: no token endpoint set (Settings › token: url)"
    );
    assert_eq!(texts(&rows)[1], "Refresh", "the rest is still there");
}

#[test]
fn a_token_secret_is_typed_hidden_and_goes_on_stdin_only() {
    let (mut k, f) = fake_22();
    let rows = level(&mut k, &[TOKEN_AT]);
    for (row, flag) in [
        ("Set Jira token", "--jira"),
        ("Set client secret", "--client-secret"),
    ] {
        let Action::Issei(Op::EditKey(n)) = k.activate(row_named(&rows, row)) else {
            panic!("{row} edits");
        };
        assert!(k.begin_edit(n, &waker()).unwrap().contains("hidden"));
        assert_eq!(k.take_edit_value(), Some(Ok(String::new())), "starts empty");
        assert_eq!(k.edit_secret(), Some(true));
        assert!(k.secret_fixed(), "no Ctrl+s");
        k.toggle_edit_secret();
        assert_eq!(k.edit_secret(), Some(true));
        assert!(k.edit_hint(false).unwrap().contains("sent on stdin"));
        let secret = format!("fake-secret{flag}-0000");
        assert_eq!(
            k.save_edit(&secret, &waker()).as_deref(),
            Some(if flag == "--jira" {
                "saving the Jira token…"
            } else {
                "saving the client secret…"
            })
        );
        assert_eq!(
            status_soon(&mut k).as_deref(),
            Some("saved jira-token (40 chars)")
        );
        let inputs = f.inputs.lock().unwrap().clone();
        assert!(inputs.contains(&(s(&["token", "set", flag, "-", "--json"]), secret.clone())));
        no_secret_in_argv(&f, &[&secret]);
    }
    // Nothing typed: nothing sent.
    let Action::Issei(Op::EditKey(n)) = k.activate(row_named(&rows, "Set Jira token")) else {
        panic!();
    };
    k.begin_edit(n, &waker());
    k.take_edit_value();
    let before = calls(&f).len();
    assert_eq!(
        k.save_edit("", &waker()).as_deref(),
        Some("nothing typed: the Jira token is unchanged")
    );
    assert_eq!(calls(&f).len(), before);
}

#[test]
fn clear_asks_twice_and_says_what_went() {
    let (mut k, f) = fake_22();
    let rows = level(&mut k, &[TOKEN_AT, 5]);
    assert_eq!(
        texts(&rows),
        ["Jira token", "Client secret", "Cached token"]
    );
    let Action::Issei(Op::Run(n)) = k.activate(&rows[0]) else {
        panic!("Clear runs");
    };
    assert_eq!(k.keys(&rows[0]), ["Enter clear (twice)"]);
    k.start_run(n, false, &waker());
    assert_eq!(
        k.take_status().as_deref(),
        Some("Enter again within 3 s to clear the Jira token")
    );
    assert!(
        !calls(&f)
            .iter()
            .any(|c| c.starts_with(&s(&["token", "clear"])))
    );
    k.start_run(n, false, &waker());
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("cleared the Jira token")
    );
    assert!(called(&f, &["token", "clear", "--jira", "--json"]));
    let Action::Issei(Op::Run(c)) = k.activate(&rows[2]) else {
        panic!();
    };
    k.start_run(c, false, &waker());
    assert!(
        k.take_status()
            .is_some_and(|m| m.starts_with("Enter again"))
    );
    k.start_run(c, false, &waker());
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("dropped the cached token")
    );
}

#[test]
fn test_runs_with_the_key_typed_and_shows_a_line_per_step() {
    let (mut k, f) = fake_22();
    level(&mut k, &[TOKEN_AT]);
    k.visit(&[TOKEN_AT], "DEMO-1", &waker());
    let rows = k.rows_at(&[TOKEN_AT], 0, "DEMO-1");
    assert_eq!(texts(&rows)[0], "Test with DEMO-1");
    let Action::Detail(id) = k.activate(&rows[0]) else {
        panic!("Test shows its steps");
    };
    assert_eq!(
        detail_text(&mut k, id),
        "ok through Jira (example.atlassian.net)\n\
         token: none used\n\
         call: GET example.atlassian.net/rest/api/2/issue/DEMO-1 → 200\n\
         found: DEMO-1 · In Progress · Story · summary 31 chars"
    );
    assert_eq!(k.detail(id).unwrap().title, "issei token test DEMO-1");
    assert!(called(&f, &["token", "test", "DEMO-1", "--json"]));
    // Exit 1 still prints the object: its error is the last line.
    k.close_detail(id);
    k.visit(&[TOKEN_AT], "BAD-1", &waker());
    let t = detail_text(&mut k, id);
    assert!(
        t.ends_with("error: the story API said 401 Unauthorized"),
        "{t}"
    );
    // Nothing typed: no KEY.
    k.close_detail(id);
    k.visit(&[TOKEN_AT], "", &waker());
    detail_text(&mut k, id);
    assert!(called(&f, &["token", "test", "--json"]));
}

#[test]
fn work_settings_edit_in_the_field_a_secret_one_on_stdin() {
    let (mut k, f) = fake_22();
    let at = [TOKEN_AT, 6];
    let rows = level(&mut k, &at);
    assert_eq!(
        texts(&rows),
        [
            "Jira URL",
            "Jira user",
            "Jira token",
            "Jira auth",
            "Token URL",
            "Token client secret",
            "Token extra",
            "Help"
        ]
    );
    assert_eq!(hint_of(row_named(&rows, "Jira token")), "********");
    assert_eq!(hint_of(row_named(&rows, "Token client secret")), "not set");
    assert!(
        !rows.iter().any(|r| hint_of(r).contains("fake-secret")),
        "a secret's value is never shown"
    );
    // An ordinary one: its value in the field; a refusal under the row.
    let Action::Issei(Op::EditKey(n)) = k.activate(row_named(&rows, "Jira auth")) else {
        panic!("a setting edits");
    };
    k.begin_edit(n, &waker());
    assert_eq!(k.take_edit_value(), Some(Ok("basic".into())));
    assert_eq!(k.edit_secret(), Some(false));
    k.save_edit("oauth", &waker());
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("issei: jira-auth: basic or bearer")
    );
    let rows = level(&mut k, &at);
    assert_eq!(
        hint_of(row_named(&rows, "Jira auth")),
        "issei: jira-auth: basic or bearer"
    );
    let Action::Issei(Op::EditKey(n)) = k.activate(row_named(&rows, "Jira auth")) else {
        panic!();
    };
    k.begin_edit(n, &waker());
    k.take_edit_value();
    k.save_edit("bearer", &waker());
    assert_eq!(status_soon(&mut k).as_deref(), Some("saved Jira auth"));
    assert!(called(
        &f,
        &["settings", "set", "jira-auth", "bearer", "--json"]
    ));
    let rows = level(&mut k, &at);
    assert_eq!(
        hint_of(row_named(&rows, "Jira auth")),
        "basic",
        "listed again"
    );
    // A secret one: starts empty, typed hidden, on stdin only.
    let Action::Issei(Op::EditKey(n)) = k.activate(row_named(&rows, "Jira token")) else {
        panic!();
    };
    assert_eq!(
        k.keys(row_named(&rows, "Jira token")),
        ["Enter set it (hidden, sent on stdin)"]
    );
    k.begin_edit(n, &waker());
    assert_eq!(
        k.take_edit_value(),
        Some(Ok(String::new())),
        "never prefilled"
    );
    assert_eq!(k.edit_secret(), Some(true));
    k.save_edit("fake-secret-new-9999", &waker());
    assert_eq!(status_soon(&mut k).as_deref(), Some("saved Jira token"));
    assert!(f.inputs.lock().unwrap().contains(&(
        s(&["settings", "set", "jira-token", "-", "--json"]),
        "fake-secret-new-9999".to_string()
    )));
    no_secret_in_argv(&f, &["fake-secret-new-9999", "fake-secret-jira-0000"]);
    // Cancel drops a work edit.
    k.begin_edit(n, &waker());
    k.cancel_edit();
    assert_eq!(k.edit_secret(), None);
}

// ───────── 3.25.0: the Debug tab (Issei 3.0.0, Kludge 8.0.0, Ply 3.5.0) ─────────

const LIST_DEBUG: &str = include_str!("../testdata/issei-3.0-spec-list-debug.json");
const EVENTS_TWO: &str = include_str!("../testdata/issei-3.0-spec-debug-events-two.jsonl");
const PLY_LS_DEBUG: &str = include_str!("../testdata/ply-3.23-spec-ls-issei.json");

/// `kludge --version` and nothing else.
struct KludgeVersion(&'static str);

impl Runner for KludgeVersion {
    fn run(
        &self,
        _args: &[String],
        _timeout: Duration,
        _cancel: Option<&AtomicBool>,
    ) -> (Option<i32>, Result<Output, Failure>) {
        (
            Some(0),
            Ok(Output {
                text: self.0.into(),
                truncated: false,
                stderr: String::new(),
            }),
        )
    }
}

/// A scratch directory for events files, never Pluck's own.
fn scratch_events(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("pluck-test-debug-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// Issei, Kludge and Ply at these versions, the debug list, Run loaded
/// and every version read.
pub(crate) const PLY_LS_PUB: &str = PLY_LS;

pub(crate) fn debug_source(
    issei: &'static str,
    kludge: &'static str,
    ply: &'static str,
    ls: &str,
    tag: &str,
) -> (IsseiSource, Arc<Fake>, Arc<crate::ply::tests::FakePly>) {
    let (mut k, f, p) = with_ply(issei, ply, ls);
    *f.list.lock().unwrap() = Some(LIST_DEBUG);
    k.kludge = Some((PathBuf::from("/x/kludge"), Arc::new(KludgeVersion(kludge))));
    // Asked again with this Kludge (the first visit had none).
    *k.kludge_version.lock().unwrap() = None;
    k.debug_alive = Duration::from_secs(60);
    k.events_dir = Some(scratch_events(tag));
    settle(&mut k, &[2], |k| {
        !loading(k, &[2]) && k.debug_gate() != Err(debug::CHECKING.to_string())
    });
    (k, f, p)
}

pub(crate) fn ply_runs(p: &crate::ply::tests::FakePly) -> Vec<Vec<String>> {
    p.calls().into_iter().filter(|c| c[0] == "run").collect()
}

/// A `ply run` that opens Kludge's or a terminal editor's pane (3.50.0:
/// its own tab, titled `kludge: <name>` / `editor: <name>`).
fn side_run(c: &[String]) -> bool {
    c[0] == "run"
        && c.windows(2).any(|w| {
            w[0] == "--title" && (w[1].starts_with("kludge: ") || w[1].starts_with("editor: "))
        })
}

/// 3.52.0: a Debug's splits, and only its: Kludge (or a terminal editor)
/// left of the Issei pane the debug tab's `ply run` named (pane 1 here),
/// 65 %, checked by Ply with `--at-title`; `--tiling manual` on the debug
/// tab alone. Nothing else splits.
fn splits_only_the_debug_tab(p: &crate::ply::tests::FakePly) {
    for c in ply_runs(p) {
        if c.iter().any(|a| a == "--split") {
            let at = c.iter().position(|a| a == "--split").unwrap();
            assert_eq!(
                c[at..at + 5],
                ["--split", "left", "--size", "65%", "--at"],
                "{c:?}"
            );
            assert_eq!(c[at + 5], "1", "the Issei pane: {c:?}");
            assert_eq!(c[at + 6], "--at-title", "{c:?}");
            assert!(c[at + 7].starts_with("debug - "), "{c:?}");
            assert!(side_run(&c), "{c:?}");
        }
        if c.iter().any(|a| a == "--tiling") {
            assert!(c.contains(&"--events".into()), "the debug tab only: {c:?}");
        }
    }
}

/// 3.50.0: no `ply run` of Run, Sync or make splits a pane (3.52.0: a
/// Debug's do, `splits_only_the_debug_tab`).
fn never_split(p: &crate::ply::tests::FakePly) {
    for c in ply_runs(p) {
        assert!(
            !c.iter()
                .any(|a| a == "--split" || a == "--at" || a == "--tiling"),
            "{c:?}"
        );
    }
}

#[test]
fn shift_enter_names_what_needs_updating_and_runs_nothing() {
    for (issei, kludge, ply, want) in [
        (
            "issei 2.2.1\n",
            "kludge 8.0.0",
            "ply 3.5.0\n",
            "Debug needs Issei 3.0.0 (this is 2.2.1)",
        ),
        (
            "issei 3.0.0\n",
            "kludge 7.7.0",
            "ply 3.4.0\n",
            "Debug needs Kludge 8.0.0 (this is 7.7.0), Ply 3.5.0 (this is 3.4.0)",
        ),
    ] {
        let (mut k, f, p) = debug_source(issei, kludge, ply, PLY_LS, "gate");
        let r = shop(&mut k);
        let Some(Op::Debug { row }) = k.debug_op(id_of(&r)) else {
            panic!("Shift+Enter debugs the row")
        };
        let before = (calls(&f).len(), p.calls().len());
        assert_eq!(k.debug(row, &waker()), DebugGo::Wait);
        assert_eq!(k.take_status().as_deref(), Some(want));
        assert_eq!(
            (calls(&f).len(), p.calls().len()),
            before,
            "nothing spawned"
        );
    }
    // No Kludge, no Ply at all.
    let (mut k, _f) = fake_with(false, "issei 3.0.0\n");
    settle(&mut k, &[2], |k| !loading(k, &[2]));
    let r = run_row(&mut k, "demo-py");
    k.debug(node_of_row(&r), &waker());
    assert_eq!(
        k.take_status().as_deref(),
        Some("Debug needs Kludge 8.0.0 (not installed), Ply 3.5.0 (not installed)")
    );
}

#[test]
fn the_chooser_starts_from_the_adapters_and_keeps_the_choice_per_row() {
    let (mut k, _f, p) = debug_source(
        "issei 3.0.0\n",
        "kludge 8.0.0",
        "ply 3.5.0\n",
        PLY_LS,
        "chooser",
    );
    let r = shop(&mut k);
    assert_eq!(k.debug(node_of_row(&r), &waker()), DebugGo::Choose);
    let at = [2, CHOOSE];
    let rows = level(&mut k, &at);
    assert_eq!(texts(&rows), ["api", "web", "worker", "cli"]);
    assert_eq!(
        rows.iter().map(tag_of).collect::<Vec<_>>(),
        ["debug", "debug", "run (no debugger)", "run (no debugger)"],
        "every app with a debugger Kludge takes is debugged the first time"
    );
    assert_eq!(
        k.crumbs(&at).last().map(String::as_str),
        Some("Debug demo-shop")
    );
    assert_eq!(k.keys(&rows[0]), ["Enter start", "Space debug or run"]);
    assert!(k.is_debug_app(id_of(&rows[1])));
    assert_eq!(k.toggle_debug(id_of(&rows[1])).as_deref(), Some("web: run"));
    assert_eq!(
        k.toggle_debug(id_of(&rows[2])).as_deref(),
        Some("worker has no debugger Kludge attaches to: it runs")
    );
    assert_eq!(tag_of(&level(&mut k, &at)[1]), "run");
    assert_eq!(
        k.debug_sel,
        BTreeMap::from([("issei:demo-shop".to_string(), vec!["api".to_string()])])
    );
    assert!(
        p.calls().iter().all(|c| c[0] != "run"),
        "Space spawns nothing"
    );
    // Config `debug_apps` through a reload: the next source has it.
    let mut cfg = crate::config::Config::default();
    cfg.debug_apps.clone_from(&k.debug_sel);
    let back: crate::config::Config =
        serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
    let (mut again, _f2, _p2) = debug_source(
        "issei 3.0.0\n",
        "kludge 8.0.0",
        "ply 3.5.0\n",
        PLY_LS,
        "chooser2",
    );
    again.set_debug_apps(&back.debug_apps);
    let r = shop(&mut again);
    again.debug(node_of_row(&r), &waker());
    assert_eq!(
        level(&mut again, &at)
            .iter()
            .map(tag_of)
            .collect::<Vec<_>>(),
        ["debug", "run", "run (no debugger)", "run (no debugger)"]
    );
    // A profile always asks; a project with one app does not.
    let pr = run_row(&mut again, "shop-local");
    assert_eq!(again.debug(node_of_row(&pr), &waker()), DebugGo::Choose);
}

/// The `ply run` that started Issei (a new debug tab, or 3.48.0 a split
/// into the target's tab), and its events file.
fn debug_tab(p: &crate::ply::tests::FakePly) -> (Vec<String>, PathBuf) {
    let t = Instant::now();
    loop {
        if let Some(c) = ply_runs(p)
            .into_iter()
            .find(|c| c.contains(&"--events".into()))
        {
            let at = c.iter().position(|a| a == "--events").unwrap();
            let path = PathBuf::from(&c[at + 1]);
            return (c, path);
        }
        assert!(t.elapsed() < Duration::from_secs(2), "no debug tab");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn the_debug_tab_then_kludge_once_beside_it_from_the_events() {
    let (mut k, f, p) = debug_source(
        "issei 3.0.0\n",
        "kludge 8.0.0",
        "ply 3.5.0\n",
        PLY_LS,
        "tab",
    );
    let r = shop(&mut k);
    k.debug(node_of_row(&r), &waker());
    let rows = level(&mut k, &[2, CHOOSE]);
    let Action::Issei(Op::DebugStart { row }) = k.activate(&rows[0]) else {
        panic!("Enter starts")
    };
    assert_eq!(k.debug_start(row, &waker()), DebugGo::Started);
    let (tab, events) = debug_tab(&p);
    let dash = tab.iter().position(|a| a == "--").unwrap();
    assert_eq!(
        tab[..dash],
        [
            "run",
            "issei",
            "--new",
            "--tab",
            "--tiling",
            "manual",
            "--cwd",
            "/Users/me",
            "--title",
            "debug - demo-shop",
            "--keep",
            "--json"
        ]
    );
    assert_eq!(
        tab[dash + 1..dash + 8],
        [
            "/x/issei",
            "launch",
            "demo-shop",
            "--env",
            "local",
            "--debug-apps",
            "api,web"
        ]
    );
    // The events file: Pluck's, 0600, in its own directory.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(&events).unwrap();
        assert_eq!(m.permissions().mode() & 0o777, 0o600);
    }
    let env = p.envs.lock().unwrap().last().unwrap().clone();
    assert!(env.iter().any(|(k, _)| k == "PATH"));
    assert!(
        !calls(&f).iter().any(|c| c[0] == "launch"),
        "Ply runs Issei"
    );
    // Issei writes the events: two debug_ready, then Kludge, once.
    std::fs::write(&events, EVENTS_TWO).unwrap();
    let t = Instant::now();
    let kludge = loop {
        if let Some(c) = ply_runs(&p).into_iter().find(|c| side_run(c)) {
            break c;
        }
        assert!(t.elapsed() < Duration::from_secs(2), "Kludge never opened");
        std::thread::sleep(Duration::from_millis(5));
    };
    // 3.52.0, the user's "they should be panes": Kludge left of Issei in
    // the debug tab, at the pane its `ply run` answered (3.50.0: a tab of
    // its own).
    assert_eq!(
        kludge[..14],
        [
            "run",
            "issei",
            "--split",
            "left",
            "--size",
            "65%",
            "--at",
            "1",
            "--at-title",
            "debug - demo-shop",
            "--cwd",
            "/Users/me",
            "--title",
            "kludge: demo-shop"
        ]
    );
    splits_only_the_debug_tab(&p);
    let dash = kludge.iter().position(|a| a == "--").unwrap();
    assert_eq!(
        kludge[dash + 1..],
        [
            "/x/kludge",
            "debug",
            "--set",
            "demo-shop",
            "--app",
            "api=/Users/me/src/demo-shop/api:5678:debugpy",
            "--app",
            "web=/Users/me/src/demo:shop/web:9229:node"
        ]
    );
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(
        ply_runs(&p).iter().filter(|c| side_run(c)).count(),
        1,
        "once"
    );
    assert_eq!(
        status_with(&mut k, "kludge: demo-shop"),
        "kludge: demo-shop: attached, left of Issei (Ply demo · tab 2)"
    );
    // The tab is a Running in Ply row.
    assert!(k.ply_runs.iter().any(|r| r.title == "debug - demo-shop"));
    // `down`: the file goes.
    let mut f2 = std::fs::OpenOptions::new()
        .append(true)
        .open(&events)
        .unwrap();
    std::io::Write::write_all(&mut f2, b"{\"type\":\"down\"}\n").unwrap();
    let t = Instant::now();
    while events.exists() {
        assert!(
            t.elapsed() < Duration::from_secs(2),
            "the events file stays"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = std::fs::remove_dir_all(k.events_dir.clone().unwrap());
}

#[test]
fn all_apps_debugged_is_mode_debug_and_a_running_tab_is_gone_to() {
    // demo-web has one app (node): no chooser, `--mode debug`.
    let (mut k, _f, p) = debug_source(
        "issei 3.0.0\n",
        "kludge 8.0.0",
        "ply 3.5.0\n",
        PLY_LS,
        "mode",
    );
    let r = run_row(&mut k, "demo-web");
    assert_eq!(k.debug(node_of_row(&r), &waker()), DebugGo::Started);
    let (tab, events) = debug_tab(&p);
    let dash = tab.iter().position(|a| a == "--").unwrap();
    assert_eq!(
        tab[dash + 1..dash + 8],
        [
            "/x/issei", "launch", "demo-web", "--env", "local", "--mode", "debug"
        ]
    );
    std::fs::write(&events, "{\"type\":\"down\"}\n").unwrap();
    // Already running (`debug - demo-shop` in `ply ls`): focus-pane, by
    // the id ls gives now, never a second launch; with Kludge 8.15.0 too
    // (3.48.0: its Kludge pane is the running launch's, never reused).
    for kludge in ["kludge 8.0.0", "kludge 8.15.0"] {
        focus_running(kludge);
    }
    let _ = std::fs::remove_dir_all(scratch_events("mode"));
}

/// Debug on a set whose launch runs, Kludge beside it: 3.50.0, its
/// Kludge pane is gone to (the debugging is there), nothing started.
fn focus_running(kludge: &'static str) {
    let (mut k, _f, p) = debug_source(
        "issei 3.0.0\n",
        kludge,
        "ply 3.5.0\n",
        PLY_LS_DEBUG,
        "focus",
    );
    let r = shop(&mut k);
    k.debug(node_of_row(&r), &waker());
    let rows = level(&mut k, &[2, CHOOSE]);
    k.debug_start(node_of_row(&r), &waker());
    let want = crate::ply::focus_args("issei", 13, "kludge: demo-shop");
    let t = Instant::now();
    while !p.calls().contains(&want) {
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", p.calls());
        std::thread::sleep(Duration::from_millis(5));
    }
    status_with(&mut k, "kludge: demo-shop");
    assert!(ply_runs(&p).is_empty(), "no second launch: {kludge}");
    assert!(
        !p.calls().iter().any(|c| c[0] == "close-pane"),
        "its Kludge stays: {kludge}"
    );
    assert!(!rows.is_empty());
    let dir = k.events_dir.clone().unwrap();
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "its file went");
    let _ = std::fs::remove_dir_all(&dir);
}

// ───────── Kludge 8.19.1: the Kludge route is one tab ─────────

/// `ply ls` once Kludge's one tab runs: pane 1 of session demo (the
/// fixture's `ply run` answer), Kludge in it.
const LS_ONE_TAB: &str = r#"[{"name":"demo","live":true,"tabs":[{"index":1,"panes":[{"id":1,"name":"debug - demo-shop","process":"kludge","idle":false}]}]}]"#;

/// Debug started on demo-shop with every app chosen, the source and its
/// fakes; Issei, Kludge at these versions, `after` what `ply ls` says
/// once a `ply run` went.
/// Kludge 8.19.1 for the one tab: `--version`, and `--stop`: the first
/// finds nothing running (the pre-step before the tab opens), the next
/// stops it. Every `--stop` kept.
#[derive(Default)]
struct StopKludge {
    version: &'static str,
    stops: std::sync::Mutex<Vec<Vec<String>>>,
}

impl Runner for StopKludge {
    fn run(
        &self,
        args: &[String],
        _timeout: Duration,
        _cancel: Option<&AtomicBool>,
    ) -> (Option<i32>, Result<Output, Failure>) {
        let ok = |text: String| {
            (
                Some(0),
                Ok(Output {
                    text,
                    truncated: false,
                    stderr: String::new(),
                }),
            )
        };
        if args.last().map(String::as_str) != Some("--stop") {
            return ok(self.version.into());
        }
        let mut stops = self.stops.lock().unwrap();
        stops.push(args.to_vec());
        if stops.len() == 1 {
            return (
                Some(1),
                Err(Failure::Exit(
                    "kludge: debug: nothing is running for project demo-shop (env local)\n".into(),
                )),
            );
        }
        ok(
            "debug project demo-shop (env local): stopped - every app down, .env files restored\n"
                .into(),
        )
    }
}

fn one_tab_debug(
    issei: &'static str,
    kludge: &'static str,
    after: Option<&str>,
    tag: &str,
) -> (
    IsseiSource,
    Arc<Fake>,
    Arc<crate::ply::tests::FakePly>,
    Arc<StopKludge>,
) {
    let (mut k, f, p) = debug_source(issei, kludge, "ply 3.23.0\n", PLY_LS, tag);
    let kl = Arc::new(StopKludge {
        version: kludge,
        ..StopKludge::default()
    });
    k.kludge = Some((PathBuf::from("/x/kludge"), kl.clone()));
    *p.ls_after_run.lock().unwrap() = after.map(str::to_string);
    let r = shop(&mut k);
    k.debug(node_of_row(&r), &waker());
    let rows = level(&mut k, &[2, CHOOSE]);
    let Action::Issei(Op::DebugStart { row }) = k.activate(&rows[0]) else {
        panic!("Enter starts")
    };
    assert_eq!(k.debug_start(row, &waker()), DebugGo::Started);
    (k, f, p, kl)
}

/// The first `ply run`, waited for.
fn first_run(p: &crate::ply::tests::FakePly) -> Vec<String> {
    let t = Instant::now();
    loop {
        if let Some(c) = ply_runs(p).into_iter().next() {
            return c;
        }
        assert!(t.elapsed() < Duration::from_secs(5), "no ply run");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Kludge 8.19.1 and Issei 5: Debug is one `ply run` of `kludge debug
/// --project` carrying the launch's options; no events, no split, no
/// Issei started by Pluck; the row says Kludge runs it, and Ctrl+k stops
/// the launch through Kludge (`--stop`), its tab then gone.
#[test]
fn kludge_8_19_1_debugs_in_one_tab() {
    let (mut k, f, p, kl) =
        one_tab_debug("issei 5.0.0\n", "kludge 8.19.1", Some(LS_ONE_TAB), "onetab");
    let tab = first_run(&p);
    let dash = tab.iter().position(|a| a == "--").unwrap();
    let mut head: Vec<&str> = vec![
        "run",
        "issei",
        "--new",
        "--tab",
        "--cwd",
        "/Users/me",
        "--title",
        "debug - demo-shop",
        "--tab-title",
        "debug - demo-shop",
    ];
    if crate::ply::no_window() {
        head.push("--no-window");
    }
    head.push("--json");
    assert_eq!(tab[..dash], head[..]);
    assert_eq!(
        tab[dash + 1..],
        [
            "/x/kludge",
            "debug",
            "--project",
            "demo-shop",
            "--env",
            "local",
            "--debug-apps",
            "api,web"
        ]
    );
    let env = p.envs.lock().unwrap().last().unwrap().clone();
    let path = &env.iter().find(|(k, _)| k == "PATH").unwrap().1;
    assert!(path.starts_with("/x:"), "Pluck's Issei first: {path}");
    status_with(&mut k, "Ctrl+k stops them");
    assert_eq!(ply_runs(&p).len(), 1, "one call: {:?}", p.calls());
    assert!(!tab.iter().any(|a| a == "--events" || a == "--keep"));
    assert!(!calls(&f).iter().any(|c| c[0] == "launch"));
    let dir = k.events_dir.clone().unwrap();
    assert_eq!(
        std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0),
        0,
        "no events file"
    );
    // Stop: through Kludge (`--stop`, the env the launch got); its pane
    // gone by itself, so Pluck closes nothing.
    let i = k
        .ply_runs
        .iter()
        .position(|r| r.title == "debug - demo-shop")
        .unwrap();
    let stop: Vec<String> = [
        "debug",
        "--project",
        "demo-shop",
        "--env",
        "local",
        "--stop",
    ]
    .map(String::from)
    .to_vec();
    assert_eq!(k.ply_runs[i].kludge_stop.as_ref(), Some(&stop));
    assert!(
        k.ply_runs[i].tag().starts_with("in Kludge"),
        "{}",
        k.ply_runs[i].tag()
    );
    let id = PLY_ID | i as u64;
    *p.ls_after_run.lock().unwrap() = Some("[]".into());
    assert_eq!(k.stop(id, &waker()).as_deref(), Some("stopping…"));
    let said = status_with(&mut k, "Kludge's tab closed");
    assert_eq!(
        said,
        "debug - demo-shop: debug project demo-shop (env local): stopped - every app down, .env files restored; Kludge's tab closed"
    );
    assert!(!p.calls().iter().any(|c| c[0] == "close-pane"));
    // The pre-step (nothing still running) and Ctrl+k: both `--stop`.
    assert_eq!(*kl.stops.lock().unwrap(), [stop.clone(), stop]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Kludge 8.19.0 or older (or Issei 4): the two-pane flow, unchanged,
/// and the footer says why. 8.19.0 has `debug --project` but no `--stop`,
/// and its pane closed by hand left the apps running.
#[test]
fn an_older_kludge_or_issei_debugs_beside_issei() {
    for (issei, kludge, why) in [
        (
            "issei 5.0.0\n",
            "kludge 8.18.0",
            "Kludge 8.19.1 debugs in one tab (this is 8.18.0); Kludge goes beside Issei",
        ),
        (
            "issei 5.0.0\n",
            "kludge 8.19.0",
            "Kludge 8.19.1 debugs in one tab (this is 8.19.0); Kludge goes beside Issei",
        ),
        (
            "issei 4.2.0\n",
            "kludge 8.19.1",
            "Kludge's one tab needs Issei 5.0.0 (this is 4.2.0); Kludge goes beside Issei",
        ),
    ] {
        let (mut k, _f, p, _kl) = one_tab_debug(issei, kludge, None, "twopane");
        let (tab, _events) = debug_tab(&p);
        assert!(tab.contains(&"--keep".into()), "{tab:?}");
        assert!(!tab.iter().any(|a| a.ends_with("kludge")), "{tab:?}");
        assert_eq!(
            status_with(&mut k, "Kludge goes beside Issei"),
            format!("debug - demo-shop: {why}")
        );
        let _ = std::fs::remove_dir_all(k.events_dir.clone().unwrap());
    }
}

/// `kludge debug --project` exiting at once (exit 1: Issei missing on
/// its PATH; exit 2): the two-pane flow runs after it, the footer naming
/// the line to run.
#[test]
fn kludge_debug_exiting_at_once_falls_back_to_two_panes() {
    let (mut k, _f, p, _kl) = one_tab_debug("issei 5.0.0\n", "kludge 8.19.1", None, "fallback");
    let one = first_run(&p);
    assert!(one.contains(&"--project".into()), "{one:?}");
    // ONE_TAB_CHECK (1.5 s) later, the two-pane flow's tab.
    let t = Instant::now();
    let tab = loop {
        if let Some(c) = ply_runs(&p)
            .into_iter()
            .find(|c| c.contains(&"--events".into()))
        {
            break c;
        }
        assert!(t.elapsed() < Duration::from_secs(10), "{:?}", p.calls());
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(tab.contains(&"--keep".into()), "{tab:?}");
    let said = status_with(&mut k, "exited at once");
    assert!(
        said.starts_with("debug - demo-shop: kludge debug --project exited at once, so Kludge goes beside Issei; to see why, run in a terminal: cd /Users/me && /x/kludge debug --project demo-shop"),
        "{said}"
    );
    let _ = std::fs::remove_dir_all(k.events_dir.clone().unwrap());
}

/// Debug again while Kludge's one tab runs: gone to, nothing started.
#[test]
fn debug_again_goes_to_the_running_one_tab() {
    let ls = r#"[{"name":"issei","live":true,"tabs":[{"index":0,"panes":[{"id":7,"name":"debug - demo-shop","process":"kludge","idle":false}]}]}]"#;
    let (mut k, _f, p) = debug_source(
        "issei 5.0.0\n",
        "kludge 8.19.1",
        "ply 3.23.0\n",
        ls,
        "again",
    );
    let r = shop(&mut k);
    k.debug(node_of_row(&r), &waker());
    k.debug_start(node_of_row(&r), &waker());
    let want = crate::ply::focus_args("issei", 7, "debug - demo-shop");
    let t = Instant::now();
    while !p.calls().contains(&want) {
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", p.calls());
        std::thread::sleep(Duration::from_millis(5));
    }
    status_with(&mut k, "Ctrl+k stops them");
    assert!(ply_runs(&p).is_empty(), "no second launch: {:?}", p.calls());
    let run = k
        .ply_runs
        .iter()
        .find(|r| r.title == "debug - demo-shop")
        .unwrap();
    assert_eq!(
        run.kludge_stop
            .as_ref()
            .and_then(|s| s.last())
            .map(String::as_str),
        Some("--stop")
    );
    let _ = std::fs::remove_dir_all(k.events_dir.clone().unwrap());
}

// ───────── 3.47.0: the debug flow says why it cannot go on ─────────

/// Append `text` to the events file, as Issei does.
fn issei_writes(events: &Path, text: &str) {
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(events)
        .unwrap();
    std::io::Write::write_all(&mut f, text.as_bytes()).unwrap();
}

/// The newest Running in Ply row titled `title` once `ok` holds.
fn debug_row(k: &mut IsseiSource, title: &str, ok: impl Fn(&PlyRun) -> bool) -> PlyRun {
    let t = Instant::now();
    loop {
        k.receive();
        if let Some(r) = k.ply_runs.iter().rev().find(|r| r.title == title)
            && ok(r)
        {
            return r.clone();
        }
        assert!(t.elapsed() < Duration::from_secs(3), "{:?}", k.ply_runs);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The footer lines said until one holds `want` (3 s at most), all kept.
fn footer_until(k: &mut IsseiSource, want: &str) -> Vec<String> {
    let t = Instant::now();
    let mut seen = Vec::new();
    loop {
        k.receive();
        let mut now = std::mem::take(&mut k.status);
        let hit = now.iter().any(|s| s.contains(want));
        seen.append(&mut now);
        if hit {
            return seen;
        }
        assert!(
            t.elapsed() < Duration::from_secs(3),
            "no footer line with {want:?} in {seen:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The detail of the tab titled `title` (`debug - demo-web`), as `Ctrl+o`
/// on its Run row shows it (3.49.0: no Running in Ply rows).
fn ply_row_detail(k: &mut IsseiSource, title: &str) -> String {
    let rows = level(k, &[2]);
    let name = title.split_once(" - ").map_or(title, |(_, n)| n);
    let name = name.strip_suffix(" (profile)").unwrap_or(name);
    let row = row_named(&rows, name).clone();
    let Some(Op::Show(id)) = k.ctrl_o(id_of(&row)) else {
        panic!("Ctrl+o shows its tab's details")
    };
    assert_eq!(
        k.ply_run(id).map(|r| r.title.as_str()),
        Some(title),
        "its tab's"
    );
    match k.detail(id).map(|d| d.body) {
        Some(Body::Text { text, .. }) => text,
        other => panic!("{other:?}"),
    }
}

/// Wait for the events file to go (the worker has ended).
fn file_goes(events: &Path) {
    let t = Instant::now();
    while events.exists() {
        assert!(
            t.elapsed() < Duration::from_secs(3),
            "the events file stays"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

const PLANNED_WEB: &str =
    r#"{"type":"planned","apps":[{"app":"demo-web","mode":"debug","adapter":"node"}]}"#;

#[test]
fn a_fail_ends_the_debug_flow_with_its_reason_and_its_last_lines_in_the_panel() {
    for (tag, tail) in [("fail-tail", true), ("fail-bare", false)] {
        let (mut k, _f, p) =
            debug_source("issei 4.2.0\n", "kludge 8.0.0", "ply 3.5.0\n", PLY_LS, tag);
        let r = run_row(&mut k, "demo-web");
        assert_eq!(k.debug(node_of_row(&r), &waker()), DebugGo::Started);
        let (_, events) = debug_tab(&p);
        let fail = if tail {
            r#"{"type":"fail","app":"demo-web","reason":"pre-flight: no node_modules (npm install)","tail":["npm ERR! missing script: dev","API_KEY=********"]}"#
        } else {
            // Issei before 4.2.0: no `tail`.
            r#"{"type":"fail","app":"demo-web","reason":"pre-flight: no node_modules (npm install)"}"#
        };
        issei_writes(
            &events,
            &format!("{PLANNED_WEB}\n{fail}\n{{\"type\":\"down\"}}\n"),
        );
        let seen = footer_until(&mut k, "the launch failed");
        let want = "debug - demo-web: the launch failed: demo-web: pre-flight: no node_modules (npm install)";
        let line = seen
            .iter()
            .find(|s| s.contains("the launch failed"))
            .unwrap();
        if tail {
            assert_eq!(
                *line,
                format!("{want} (its last 2 lines: Ctrl+o on its Run row)")
            );
        } else {
            assert_eq!(*line, want);
        }
        file_goes(&events);
        // The row: failed, why as its hint, the lines in its detail.
        let row = debug_row(&mut k, "debug - demo-web", |r| r.failed.is_some());
        assert_eq!(row.tag(), "failed");
        assert_eq!(
            row.hint(),
            "the launch failed: demo-web: pre-flight: no node_modules (npm install)"
        );
        let d = ply_row_detail(&mut k, "debug - demo-web");
        assert!(
            d.contains("Debug failed: the launch failed: demo-web: pre-flight"),
            "{d}"
        );
        if tail {
            assert!(
                d.contains(
                    "Its last lines, as Issei sent them (secrets masked):\n  npm ERR! missing script: dev\n  API_KEY=********\n"
                ),
                "{d}"
            );
        } else {
            assert!(!d.contains("Its last lines"), "{d}");
        }
        assert!(crate::brand::said().contains(&format!("issei: {want}")));
        assert!(ply_runs(&p).iter().all(|c| !side_run(c)), "no Kludge");
        let _ = std::fs::remove_dir_all(k.events_dir.clone().unwrap());
    }
}

/// The rehearsal: two apps with no venv, each a `fail` in one launch.
#[test]
fn two_apps_failed_are_both_in_the_footer_the_hint_and_the_detail() {
    let (mut k, _f, p) = debug_source(
        "issei 4.2.0\n",
        "kludge 8.0.0",
        "ply 3.5.0\n",
        PLY_LS,
        "fails-two",
    );
    debug_shop(&mut k);
    let (_, events) = debug_tab(&p);
    let api = r#"{"type":"fail","app":"api","reason":"no venv at /Users/me/src/demo-shop/api/.venv; run uv sync in api, or name one: issei app set demo-shop api --venv <path>","tail":["error: No virtual environment found","TOKEN=********"]}"#;
    let web = r#"{"type":"fail","app":"web","reason":"no venv"}"#;
    issei_writes(
        &events,
        &format!("{PLANNED_SHOP}\n{api}\n{web}\n{{\"type\":\"down\"}}\n"),
    );
    let seen = footer_until(&mut k, "apps failed");
    let why = "2 apps failed: api: no venv at /Users/me/src/demo-shop/api/.venv...; web: no venv";
    // The footer names the reason, its path cut (3.48.0); the hint and
    // the detail keep it whole.
    assert!(
        seen.contains(
            &"debug - demo-shop: 2 apps failed: api: no venv at …/api/.venv...; web: no venv (their last lines: Ctrl+o on its Run row)"
                .to_string()
        ),
        "{seen:?}"
    );
    assert!(
        !seen
            .iter()
            .any(|s| s.contains("/Users/me/src/demo-shop/api")),
        "no whole path in a footer: {seen:?}"
    );
    assert!(
        seen.iter()
            .any(|s| s.starts_with("debug - demo-shop: api: no venv"))
    );
    assert!(seen.iter().any(|s| s == "debug - demo-shop: web: no venv"));
    file_goes(&events);
    let row = debug_row(&mut k, "debug - demo-shop", |r| r.failed.is_some());
    assert_eq!(row.tag(), "failed");
    assert_eq!(row.hint(), why);
    let d = ply_row_detail(&mut k, "debug - demo-shop");
    assert!(d.contains(&format!("Debug failed: {why}\n")), "{d}");
    assert!(
        d.contains(
            "\napi: no venv at /Users/me/src/demo-shop/api/.venv; run uv sync in api, or name one: issei app set demo-shop api --venv <path>\n  error: No virtual environment found\n  TOKEN=********\n"
        ),
        "{d}"
    );
    assert!(d.contains("\nweb: no venv\n  (no lines sent)\n"), "{d}");
    assert!(crate::brand::said().contains(&format!(
        "issei: debug - demo-shop: {why} (2 lines of theirs are in the row's details)"
    )));
    let _ = std::fs::remove_dir_all(k.events_dir.clone().unwrap());
}

#[test]
fn a_debug_tab_gone_with_nothing_said_says_so_with_the_command() {
    let (mut k, _f, p) = debug_source(
        "issei 3.0.0\n",
        "kludge 8.0.0",
        "ply 3.5.0\n",
        PLY_LS,
        "vanish",
    );
    // `ply ls` (PLY_LS) has no debug tab: gone at the first look.
    k.debug_alive = Duration::from_millis(50);
    let r = run_row(&mut k, "demo-web");
    k.debug(node_of_row(&r), &waker());
    let (_, events) = debug_tab(&p);
    let seen = footer_until(&mut k, "without saying why");
    assert!(
        seen.contains(
            &"debug - demo-web: the launch ended without saying why; run it in a terminal: cd /Users/me && /x/issei launch demo-web --env local --mode debug --force".to_string()
        ),
        "{seen:?}"
    );
    file_goes(&events);
    let row = debug_row(&mut k, "debug - demo-web", |r| r.failed.is_some());
    assert_eq!(row.tag(), "failed");
    assert!(
        crate::brand::said().contains(
            "issei: debug - demo-web: the launch ended without saying why; run it in a terminal: cd /Users/me && /x/issei launch"
        )
    );
    let _ = std::fs::remove_dir_all(k.events_dir.clone().unwrap());
}

const PLANNED_SHOP: &str = r#"{"type":"planned","apps":[{"app":"api","mode":"debug","adapter":"debugpy"},{"app":"web","mode":"debug","adapter":"node"}]}"#;
const READY_API: &str = r#"{"type":"debug_ready","app":"api","adapter":"debugpy","port":5678,"pid":41,"root":"/r","cwd":"/r/api","launch_json":null,"config":"issei: api"}"#;

/// demo-shop's chooser, Enter: api and web debugged.
fn debug_shop(k: &mut IsseiSource) {
    let r = shop(k);
    k.debug(node_of_row(&r), &waker());
    let rows = level(k, &[2, CHOOSE]);
    let Action::Issei(Op::DebugStart { row }) = k.activate(&rows[0]) else {
        panic!("Enter starts")
    };
    assert_eq!(k.debug_start(row, &waker()), DebugGo::Started);
}

#[test]
fn waiting_says_what_for_then_kludge_opens_with_the_ready_ones_and_names_the_rest() {
    let (mut k, _f, p) = debug_source(
        "issei 3.0.0\n",
        "kludge 8.0.0",
        "ply 3.5.0\n",
        PLY_LS,
        "partial",
    );
    // Long enough for the checks while it waits on a loaded machine.
    k.debug_quiet = Duration::from_millis(1500);
    debug_shop(&mut k);
    let (_, events) = debug_tab(&p);
    issei_writes(&events, &format!("{PLANNED_SHOP}\n{READY_API}\n"));
    footer_until(&mut k, "debug - demo-shop: waiting for web (1 of 2 ready)");
    let row = debug_row(&mut k, "debug - demo-shop", |r| r.note.is_some());
    assert_eq!(row.tag(), "waiting for web (1 of 2 ready)");
    assert!(
        crate::brand::said().contains("issei: debug - demo-shop: waiting for web (1 of 2 ready)")
    );
    assert!(
        ply_runs(&p).iter().all(|c| !side_run(c)),
        "no Kludge while it waits"
    );
    // Nothing new for `debug_quiet`: Kludge with api, web named.
    let seen = footer_until(&mut k, "kludge: demo-shop: attached");
    assert!(
        seen.contains(&"debug - demo-shop: stopped waiting: web never reported in 1 s".to_string()),
        "{seen:?}"
    );
    let kludge = ply_runs(&p).into_iter().find(|c| side_run(c)).unwrap();
    let dash = kludge.iter().position(|a| a == "--").unwrap();
    assert_eq!(
        kludge[dash + 1..],
        [
            "/x/kludge",
            "debug",
            "--set",
            "demo-shop",
            "--app",
            "api=/r/api:5678:debugpy"
        ]
    );
    let row = debug_row(&mut k, "debug - demo-shop", |r| {
        r.note.as_deref() == Some("Kludge without web (never reported)")
    });
    assert!(row.failed.is_none());
    issei_writes(&events, "{\"type\":\"down\"}\n");
    file_goes(&events);
    let _ = std::fs::remove_dir_all(k.events_dir.clone().unwrap());
}

#[test]
fn waiting_with_none_ready_stops_and_reports_kludge_not_opened() {
    let (mut k, _f, p) = debug_source(
        "issei 3.0.0\n",
        "kludge 8.0.0",
        "ply 3.5.0\n",
        PLY_LS,
        "none",
    );
    k.debug_quiet = Duration::from_millis(300);
    debug_shop(&mut k);
    let (_, events) = debug_tab(&p);
    issei_writes(&events, &format!("{PLANNED_SHOP}\n"));
    let seen = footer_until(&mut k, "Kludge not opened");
    assert!(seen.contains(&"debug - demo-shop: waiting for api, web (0 of 2 ready)".to_string()));
    assert!(
        seen.contains(
            &"debug - demo-shop: Kludge not opened: no debugger is listening (api: never reported in 300 ms; web: never reported in 300 ms)"
                .to_string()
        ),
        "{seen:?}"
    );
    let row = debug_row(&mut k, "debug - demo-shop", |r| r.failed.is_some());
    assert_eq!(row.tag(), "running, Kludge not opened", "Issei runs on");
    assert!(ply_runs(&p).iter().all(|c| !side_run(c)));
    assert!(crate::brand::said().contains(
        "issei: debug - demo-shop: Kludge not opened: no debugger is listening (api: never reported in 300 ms"
    ));
    issei_writes(&events, "{\"type\":\"down\"}\n");
    file_goes(&events);
    let row = debug_row(&mut k, "debug - demo-shop", |r| r.over);
    assert_eq!(row.tag(), "failed");
    let _ = std::fs::remove_dir_all(k.events_dir.clone().unwrap());
}

/// Ply kept the slot of the debug session's only pane with a shell in
/// it, under the debug tab's name, when Issei ended (`mux.rs`
/// `remove_pane`).
const PLY_LS_LEFTOVER: &str = r#"[{"last_used":1762900000,"live":true,"name":"issei","tabs":[{"active":true,"index":0,"name":"debug - demo-shop","panes":[{"cwd":"/Users/me/src/demo-shop","focused":true,"id":12,"idle":false,"index":1,"name":"debug - demo-shop","process":"bash","title":""}]}],"windows_open":1}]"#;

#[test]
fn a_shell_left_under_the_debug_tabs_name_is_closed_once_the_new_tab_is_open() {
    let (mut k, _f, p) = debug_source(
        "issei 3.0.0\n",
        "kludge 8.0.0",
        "ply 3.5.0\n",
        PLY_LS_LEFTOVER,
        "leftover",
    );
    debug_shop(&mut k);
    let (_, events) = debug_tab(&p);
    let close = crate::ply::close_args("issei", 12, "debug - demo-shop", true);
    let t = Instant::now();
    while !p.calls().contains(&close) {
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", p.calls());
        std::thread::sleep(Duration::from_millis(5));
    }
    let calls = p.calls();
    // 3.50.0: a new tab (3.48.0 to 3.49.0 split Issei beside the shell
    // left under its name); the shell goes after. 3.52.0: Kludge then
    // joins Issei in that new tab, never the shell's.
    let opened = calls
        .iter()
        .position(|c| c[0] == "run" && c.contains(&"--events".into()))
        .unwrap();
    assert_eq!(
        calls[opened][..8],
        [
            "run",
            "issei",
            "--new",
            "--tab",
            "--tiling",
            "manual",
            "--cwd",
            "/Users/me"
        ],
        "{:?}",
        calls[opened]
    );
    splits_only_the_debug_tab(&p);
    let closed = calls.iter().position(|c| *c == close).unwrap();
    assert!(
        opened < closed,
        "the new launch first, then the leftover goes"
    );
    assert_eq!(
        calls.iter().filter(|c| c[0] == "close-pane").count(),
        1,
        "closed once: {calls:?}"
    );
    assert!(
        calls.iter().all(|c| c[0] != "focus-pane"),
        "a shell is not gone to"
    );
    assert_eq!(
        calls.iter().filter(|c| c[0] == "run").count(),
        1,
        "one run: Issei, in its new tab"
    );
    assert!(crate::brand::said().contains(
        "issei: debug - demo-shop: pane 12 has that name but its launch has ended; starting a new one"
    ));
    issei_writes(&events, "{\"type\":\"down\"}\n");
    file_goes(&events);
    let _ = std::fs::remove_dir_all(k.events_dir.clone().unwrap());
}

/// The debug session saved, not live: Ply saves a session when its last
/// pane closes.
const PLY_LS_SAVED: &str = r#"[{"last_used":1762900000,"live":false,"name":"issei","tabs":[{"active":true,"index":0,"name":"debug - demo-shop","panes":[{"cwd":"/Users/me/src/demo-shop","focused":true,"id":5,"idle":false,"index":1,"name":"debug - demo-shop","process":"","title":""}]}],"windows_open":0}]"#;

/// What `ply run debug --new --tab` left: Ply brought the saved session
/// back, its tab 0 a fresh shell under the old name (pane 17), and the
/// launch in tab 1 (pane 1, `ply run`'s answer).
const PLY_LS_REVIVED: &str = r#"[{"last_used":1762900100,"live":true,"name":"issei","tabs":[{"active":false,"index":0,"name":"debug - demo-shop","panes":[{"cwd":"/Users/me/src/demo-shop","focused":true,"id":17,"idle":true,"index":1,"name":"debug - demo-shop","process":"zsh","title":""}]},{"active":true,"index":1,"name":"debug - demo-shop","panes":[{"cwd":"/Users/me/src/demo-shop","focused":true,"id":1,"idle":false,"index":1,"name":"debug - demo-shop","process":"issei","title":""}]}],"windows_open":1}]"#;

#[test]
fn a_shell_ply_revives_under_the_debug_tabs_name_is_closed_after_the_new_tab() {
    let (mut k, _f, p) = debug_source(
        "issei 3.0.0\n",
        "kludge 8.0.0",
        "ply 3.5.0\n",
        PLY_LS_SAVED,
        "revived",
    );
    *p.ls_after_run.lock().unwrap() = Some(PLY_LS_REVIVED.into());
    debug_shop(&mut k);
    let (_, events) = debug_tab(&p);
    let close = crate::ply::close_args("issei", 17, "debug - demo-shop", true);
    let t = Instant::now();
    while !p.calls().contains(&close) {
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", p.calls());
        std::thread::sleep(Duration::from_millis(5));
    }
    let calls = p.calls();
    let opened = calls
        .iter()
        .position(|c| c[0] == "run" && c.contains(&"--events".into()))
        .unwrap();
    let closed = calls.iter().position(|c| *c == close).unwrap();
    assert!(
        opened < closed,
        "the new tab first, then the revived shell goes"
    );
    assert_eq!(
        calls.iter().filter(|c| c[0] == "close-pane").count(),
        1,
        "only the shell; never the launch just opened: {calls:?}"
    );
    assert!(calls.iter().all(|c| c[0] != "focus-pane"));
    assert_eq!(calls.iter().filter(|c| c[0] == "run").count(), 1);
    assert!(crate::brand::said().contains(
        "issei: debug - demo-shop: pane 17 has this tab's name but no launch in it; closing it"
    ));
    issei_writes(&events, "{\"type\":\"down\"}\n");
    file_goes(&events);
    let _ = std::fs::remove_dir_all(k.events_dir.clone().unwrap());
}

#[test]
fn issei_3_branches_a_story_in_kludges_git_tab_where_you_pick() {
    let (mut k, f, p) = debug_source(
        "issei 3.0.0\n",
        "kludge 8.0.0",
        "ply 3.5.0\n",
        PLY_LS,
        "branch",
    );
    let stories = level(&mut k, &[3]);
    let n = node_of_row(&stories[0]);
    assert_eq!(k.ctrl_enter(id_of(&stories[0])), Some(Op::Branch(n)));
    assert!(
        k.keys(&stories[0])
            .contains(&"Ctrl+Enter branch in Kludge's Git tab".to_string())
    );
    assert_eq!(
        k.branch(n, &waker()).as_deref(),
        Some("DEMO-1: reading its repos…")
    );
    let t = Instant::now();
    let nav = loop {
        if let Some(nav) = k.take_nav() {
            break nav;
        }
        assert!(t.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(called(&f, &["story", "show", "DEMO-1", "--json"]));
    let Nav::Pick(b) = nav else {
        panic!("one repo: the picker")
    };
    k.set_picker(b);
    let rows = level(&mut k, &[3, PICK]);
    let notes = rows
        .iter()
        .find(|r| texts(std::slice::from_ref(r))[0] == "notes")
        .unwrap();
    let Action::Issei(Op::RunIn(place)) = k.activate(notes) else {
        panic!("a place")
    };
    assert_eq!(k.run_in(place, &waker()), RunIn::Started);
    status_with(&mut k, "running in Ply");
    let run = ply_runs(&p).pop().unwrap();
    let title = run.iter().position(|a| a == "--title").unwrap();
    assert_eq!(run[title + 1], "kludge · demo-shop");
    let dash = run.iter().position(|a| a == "--").unwrap();
    assert_eq!(run[dash + 1..], ["/x/kludge", "--tab", "g"]);
    assert!(
        !calls(&f)
            .iter()
            .any(|c| c.starts_with(&s(&["story", "prep"])))
    );
    // Several repos: which one, first.
    k.branch_roots(
        "DEMO-2".into(),
        Ok(vec![
            ("demo-shop".into(), "/Users/me/src/demo-shop".into()),
            ("demo-web".into(), "/Users/me/src/demo-web".into()),
        ]),
    );
    assert_eq!(k.take_nav(), Some(Nav::Choose));
    assert_eq!(
        texts(&k.rows_at(&[3, CHOOSE], 0, "")),
        ["~/src/demo-shop", "~/src/demo-web"]
    );
    // Before Issei 3.0.0: story prep, as before.
    let (mut old, _) = fake();
    let stories = level(&mut old, &[3]);
    assert_eq!(
        old.ctrl_enter(id_of(&stories[0])),
        Some(Op::Run(node_of_row(&stories[0])))
    );
}

// ───────── 3.26.0: Jira keys and people in Stories (Issei 3.1.0) ─────────

/// Stories' place in the top level.
const STORIES_AT: usize = 3;

/// Issei 3.1.0, Stories loaded (3.33.0: and your Jira issues in).
fn stories_31(version: &'static str) -> (IsseiSource, Arc<Fake>) {
    let (mut k, f) = fake_with(false, version);
    level(&mut k, &[STORIES_AT]);
    mine_in(&mut k);
    (k, f)
}

/// Until Stories' `story find @me` is in (3.33.0).
fn mine_in(k: &mut IsseiSource) {
    settle(k, &[STORIES_AT], |k| !k.mine_waiting());
}

/// What typing `q` at Stories lists, a keypress at a time.
fn typed(k: &mut IsseiSource, q: &str) -> Vec<Row> {
    let mut s = String::new();
    for c in q.chars() {
        s.push(c);
        k.visit(&[STORIES_AT], &s, &waker());
    }
    k.rows_at(&[STORIES_AT], 0, q)
}

/// `story find` calls but Stories' own `story find @me --json`.
fn finds(f: &Fake) -> usize {
    calls(f)
        .iter()
        .filter(|c| c.starts_with(&s(&["story", "find"])) && !is_mine(c))
        .count()
}

fn is_mine(c: &[String]) -> bool {
    c == s(&["story", "find", "@me", "--json"])
}

/// `story find @me --json` calls (3.33.0: Stories' own, and `@me` typed).
fn mine_finds(f: &Fake) -> usize {
    calls(f).iter().filter(|c| is_mine(c)).count()
}

/// The person's issues once loaded (Enter on the find row, `Op::Find`).
fn find_level(k: &mut IsseiSource, row: &Row) -> Vec<Row> {
    let Action::Issei(Op::Find(n)) = k.activate(row) else {
        panic!("the find row finds: {row:?}")
    };
    k.set_finder(n);
    level(k, &[STORIES_AT, FIND])
}

#[test]
fn a_typed_key_offers_add_story_upper_case_and_a_stored_one_is_its_own_row() {
    let (mut k, f) = stories_31("issei 3.1.0\n");
    let rows = typed(&mut k, "proj-2134");
    // 3.33.0: the typed key leads; your Jira issue of that key follows.
    assert_eq!(
        texts(&rows),
        [
            "Add story PROJ-2134",
            "PROJ-2134  Retry the nightly flow sync"
        ]
    );
    assert_eq!(hint_of(&rows[0]), "issei story add PROJ-2134");
    assert_eq!(k.keys(&rows[0]), ["Enter add it to your stories"]);
    let n = id_of(&rows[0]) as usize;
    assert_eq!(k.activate(&rows[0]), Action::Issei(Op::AddStory(n)));
    let lists = |f: &Fake| {
        calls(f)
            .iter()
            .filter(|c| *c == &s(&["story", "list", "--json"]))
            .count()
    };
    assert_eq!(lists(&f), 1);
    assert_eq!(
        k.add_story(n, &waker()).as_deref(),
        Some("adding PROJ-2134…")
    );
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("added PROJ-2134 to your stories")
    );
    assert!(called(&f, &["story", "add", "PROJ-2134"]));
    // Stories lists again; the key is stored now: no Add row.
    level(&mut k, &[STORIES_AT]);
    mine_in(&mut k);
    assert_eq!(lists(&f), 2);
    assert!(!texts(&typed(&mut k, "proj-2134")).contains(&"Add story PROJ-2134".into()));
    // A key already stored is just its row, as typing filters.
    assert_eq!(
        texts(&typed(&mut k, "demo-1")),
        ["DEMO-1  Add a fake refund endpoint"]
    );
    // Not a key: no Add row.
    for q in ["PROJ-", "2134-PROJ", "a b-1"] {
        assert!(
            !texts(&typed(&mut k, q))
                .iter()
                .any(|t| t.starts_with("Add story")),
            "{q}"
        );
    }
    assert_eq!(finds(&f), 0);
    // 3.33.0: Stories' own, on opening and on listing again.
    assert_eq!(mine_finds(&f), 2);
}

#[test]
fn at_person_finds_their_open_issues_on_enter_only_and_enter_adds_or_opens() {
    let (mut k, f) = stories_31("issei 3.1.0\n");
    let rows = typed(&mut k, "@vgupta");
    assert_eq!(texts(&rows)[0], "Find @vgupta's open Jira issues");
    // Typing ran nothing; neither did drawing the row's keys.
    let _ = k.keys(&rows[0]);
    std::thread::sleep(Duration::from_millis(20));
    k.receive();
    assert_eq!(finds(&f), 0, "never per keypress");
    let found = find_level(&mut k, &rows[0]);
    assert!(called(&f, &["story", "find", "@vgupta", "--json"]));
    assert_eq!(
        texts(&found),
        [
            "Include done",
            "PROJ-2134  In Progress  Retry the nightly flow sync  Fake User",
            "DEMO-1  To Do  Add a fake refund endpoint  Fake User",
            "PROJ-77  No status yet",
        ]
    );
    assert_eq!(
        k.crumbs(&[STORIES_AT, FIND]),
        ["Projects", "Stories", "Find @vgupta's open Jira issues"]
    );
    // A stored one says so, and Enter opens it as Stories does.
    assert_eq!(tag_of(&found[2]), "stored");
    assert_eq!(tag_of(&found[1]), "");
    let stored = id_of(&found[2]);
    assert_eq!(k.activate(&found[2]), Action::Detail(stored));
    assert!(detail_text(&mut k, stored).contains("refund"));
    // Any other adds it.
    let n = id_of(&found[1]) as usize;
    assert_eq!(k.activate(&found[1]), Action::Issei(Op::AddStory(n)));
    k.add_story(n, &waker());
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("added PROJ-2134 to your stories")
    );
    let again = level(&mut k, &[STORIES_AT, FIND]);
    assert_eq!(tag_of(&again[1]), "stored");
    assert_eq!(finds(&f), 1, "adding ran no find");
    // Include done: `--all`, a level of its own.
    assert_eq!(k.activate(&again[0]), Action::Descend(0));
    let all = level(&mut k, &[STORIES_AT, FIND, 0]);
    assert!(called(&f, &["story", "find", "@vgupta", "--all", "--json"]));
    assert_eq!(
        texts(&all),
        [
            "PROJ-2134  In Progress  Retry the nightly flow sync  Fake User",
            "PROJ-12  Done  Shipped last week  Fake User",
        ]
    );
    // @me is the signed-in user: `@me` as typed (back at Stories, its
    // own `find @me` runs first, 3.33.0).
    let rows = typed(&mut k, "@me");
    mine_in(&mut k);
    assert_eq!(texts(&rows)[0], "Find @me's open Jira issues");
    let before = mine_finds(&f);
    find_level(&mut k, &rows[0]);
    assert_eq!(mine_finds(&f), before + 1);
}

#[test]
fn story_find_exit_3_points_at_the_jira_token_exit_1_says_issei_and_none_says_so() {
    let (mut k, _) = stories_31("issei 3.1.0\n");
    let rows = typed(&mut k, "@nojira");
    let got = find_level(&mut k, &rows[0]);
    assert_eq!(texts(&got), [format!("({})", parse::JIRA_UNSET)]);
    assert!(parse::JIRA_UNSET.contains("Run › Projects › Token"));
    let detail = detail_text(&mut k, id_of(&got[0]));
    assert!(detail.contains("no Jira token"), "{detail}");
    let rows = typed(&mut k, "@nobody");
    let got = find_level(&mut k, &rows[0]);
    assert_eq!(
        texts(&got),
        ["(issei: story find: no Jira user matches `nobody`)"]
    );
    let rows = typed(&mut k, "@quiet");
    let got = find_level(&mut k, &rows[0]);
    assert_eq!(texts(&got), ["Include done", "(no open issues for @quiet)"]);
}

#[test]
fn before_issei_3_1_the_at_row_says_it_needs_3_1_and_runs_nothing() {
    let (mut k, f) = stories_31("issei 3.0.0\n");
    let rows = typed(&mut k, "@vgupta");
    assert_eq!(
        texts(&rows),
        ["(Find @vgupta's open Jira issues needs Issei 3.1.0 (this is 3.0.0))"]
    );
    assert_eq!(k.activate(&rows[0]), Action::Nothing);
    // A key still adds (Pluck writes it upper case itself).
    assert_eq!(texts(&typed(&mut k, "proj-9")), ["Add story PROJ-9"]);
    std::thread::sleep(Duration::from_millis(20));
    k.receive();
    assert_eq!(finds(&f), 0);
    // 3.33.0: nor does Stories ask for your Jira issues.
    assert_eq!(mine_finds(&f), 0);
    assert!(!k.mine_waiting());
    assert_eq!(
        texts(&k.rows_at(&[STORIES_AT], 0, "")),
        ["DEMO-1  Add a fake refund endpoint", "Help"]
    );
}

// ───────── 3.33.0: your open Jira issues at Stories ─────────

/// A stored story and two of your Jira issues starting `PAY`, and others.
const PAY_STORIES: &str = r#"[
  {"key": "PAY-1", "summary": "Refund webhook retries", "state": "started", "status": "In Progress", "source": "jira", "repos": []},
  {"key": "DEMO-1", "summary": "Add a fake refund endpoint", "state": "new", "source": "manual", "repos": []}
]"#;
const PAY_MINE: &str = r#"[
  {"key": "PAY-7", "summary": "Payout report totals", "status": "To Do", "type": "Story", "assignee": "Fake User", "updated": "2026-11-17T10:00:00Z", "url": "https://jira.work.example/browse/PAY-7", "stored": false},
  {"key": "PAY-1", "summary": "Refund webhook retries", "status": "In Progress", "type": "Story", "assignee": "Fake User", "updated": "2026-11-16T10:00:00Z", "url": "https://jira.work.example/browse/PAY-1", "stored": true},
  {"key": "OPS-3", "summary": "Rotate the queue keys", "status": "In Review", "type": "Task", "assignee": "Fake User", "updated": "2026-11-15T10:00:00Z", "url": "https://jira.work.example/browse/OPS-3", "stored": false}
]"#;

/// Issei 3.1.0 whose `story find @me` answers `mine`, Stories loaded and
/// it in.
fn stories_mine(mine: Option<(i32, &'static str)>) -> (IsseiSource, Arc<Fake>) {
    let (mut k, f) = fake_with(false, "issei 3.1.0\n");
    *f.mine.lock().unwrap() = mine;
    level(&mut k, &[STORIES_AT]);
    mine_in(&mut k);
    (k, f)
}

fn lists(f: &Fake) -> usize {
    calls(f)
        .iter()
        .filter(|c| *c == &s(&["story", "list", "--json"]))
        .count()
}

#[test]
fn opening_stories_lists_yours_then_your_open_jira_issues_then_help() {
    let (mut k, f) = stories_mine(None);
    assert_eq!(lists(&f), 1);
    assert_eq!(mine_finds(&f), 1, "once, on its own thread");
    let rows = k.rows_at(&[STORIES_AT], 0, "");
    // DEMO-1 is stored: its own row stands, not twice.
    assert_eq!(
        texts(&rows),
        [
            "DEMO-1  Add a fake refund endpoint",
            "PROJ-2134  Retry the nightly flow sync",
            "PROJ-77  No status yet",
            "Help",
        ]
    );
    assert_eq!(hint_of(&rows[1]), "Jira · In Progress · not added");
    assert_eq!(hint_of(&rows[2]), "Jira · not added");
    assert_eq!(k.keys(&rows[1]), ["Enter add (issei story add)"]);
    let n = id_of(&rows[1]) as usize;
    assert_eq!(k.activate(&rows[1]), Action::Issei(Op::AddStory(n)));
    // The stored row is a story as before; the count is the stored ones.
    assert_eq!(k.activate(&rows[0]), Action::Detail(id_of(&rows[0])));
    let top = k.rows_at(&[], 0, "");
    assert_eq!(tag_of(&top[STORIES_AT]), "1");
    // Drawing and typing ask nothing more; entering Stories again does.
    for _ in 0..5 {
        k.visit(&[STORIES_AT], "", &waker());
    }
    typed(&mut k, "proj");
    std::thread::sleep(Duration::from_millis(20));
    k.receive();
    assert_eq!(mine_finds(&f), 1);
    assert_eq!(lists(&f), 1);
    k.visit(&[], "", &waker());
    k.visit(&[STORIES_AT], "", &waker());
    mine_in(&mut k);
    assert_eq!(mine_finds(&f), 2, "fetched again on entering");
    // The same issue keeps its row (its id) across fetches.
    let again = k.rows_at(&[STORIES_AT], 0, "");
    assert_eq!(id_of(&again[1]), n as u64);
}

#[test]
fn the_stored_rows_never_wait_for_jira_and_keep_their_rows_when_it_joins() {
    let (mut k, f) = fake_with(false, "issei 3.1.0\n");
    f.hold.store(true, Ordering::Relaxed);
    let t = Instant::now();
    let before = level(&mut k, &[STORIES_AT]);
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    assert_eq!(
        texts(&before),
        ["DEMO-1  Add a fake refund endpoint", "Help"]
    );
    assert!(k.mine_waiting());
    assert!(!k.take_mine_joined());
    f.hold.store(false, Ordering::Relaxed);
    mine_in(&mut k);
    assert!(k.take_mine_joined());
    assert!(!k.take_mine_joined(), "taken once");
    let after = k.rows_at(&[STORIES_AT], 0, "");
    assert_eq!(after.len(), 4);
    assert_eq!(id_of(&after[0]), id_of(&before[0]));
    assert_eq!(id_of(&after[3]), id_of(&before[1]), "Help moved down");
}

#[test]
fn enter_on_a_jira_row_adds_it_once_and_stories_lists_it_stored_highlighted() {
    let (mut k, f) = stories_mine(None);
    let rows = k.rows_at(&[STORIES_AT], 0, "");
    let Action::Issei(Op::AddStory(n)) = k.activate(&rows[2]) else {
        panic!("a Jira row adds: {:?}", rows[2])
    };
    assert_eq!(k.add_story(n, &waker()).as_deref(), Some("adding PROJ-77…"));
    assert_eq!(
        status_soon(&mut k).as_deref(),
        Some("added PROJ-77 to your stories")
    );
    let again = level(&mut k, &[STORIES_AT]);
    let adds = calls(&f)
        .iter()
        .filter(|c| c.starts_with(&s(&["story", "add"])))
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(adds, [s(&["story", "add", "PROJ-77"])]);
    assert_eq!(lists(&f), 2, "Stories lists again");
    // Stored now: its row is the stored one, highlighted; the Jira row
    // is gone.
    assert_eq!(k.take_preselect(&[STORIES_AT]), Some(1));
    mine_in(&mut k);
    let rows = k.rows_at(&[STORIES_AT], 0, "");
    assert_eq!(texts(&again)[..2], texts(&rows)[..2]);
    assert_eq!(
        texts(&rows),
        [
            "DEMO-1  Add a fake refund endpoint",
            "PROJ-77  added PROJ-77",
            "PROJ-2134  Retry the nightly flow sync",
            "Help",
        ]
    );
    assert_eq!(hint_of(&rows[1]), "new");
    // The flow continues as designed: Enter shows it, Ctrl+Enter branches.
    assert_eq!(k.activate(&rows[1]), Action::Detail(id_of(&rows[1])));
    assert_eq!(k.keys(&rows[1])[0], "Enter details");
}

#[test]
fn jira_exit_3_is_one_dim_row_to_token_settings_exit_1_says_issei_and_none_is_nothing() {
    let (mut k, _) = stories_mine(Some((3, FIND_NO_JIRA)));
    let rows = k.rows_at(&[STORIES_AT], 0, "");
    assert_eq!(
        texts(&rows),
        [
            "DEMO-1  Add a fake refund endpoint",
            "(Jira: issei: story find: no Jira token (issei token set --jira -))",
            "Help",
        ]
    );
    assert_eq!(k.activate(&rows[1]), Action::Issei(Op::JiraSettings));
    assert_eq!(
        k.keys(&rows[1]),
        ["Enter set the Jira address and token (Token › Settings)"]
    );
    // Token › Settings, the place `JIRA_UNSET` names.
    let path = k.settings_path().unwrap();
    assert_eq!(path, [6, 6]);
    level(&mut k, &path[..1]);
    let settings = level(&mut k, &path);
    assert_eq!(k.crumbs(&path), ["Projects", "Token", "Settings"]);
    assert!(texts(&settings).contains(&"Jira URL".to_string()));
    // Typed text filters the issues; the dim row is for the list.
    assert!(
        texts(&typed(&mut k, "demo"))
            .iter()
            .all(|t| !t.starts_with("(Jira"))
    );

    let (k, _) = stories_mine(Some((1, "issei: story find: Jira answered 500\n")));
    let rows = k.rows_at(&[STORIES_AT], 0, "");
    assert_eq!(
        texts(&rows),
        [
            "DEMO-1  Add a fake refund endpoint",
            "(Jira: issei: story find: Jira answered 500)",
            "Help",
        ]
    );
    assert_eq!(k.activate(&rows[1]), Action::Nothing);

    let (k, _) = stories_mine(Some((0, "[]")));
    assert_eq!(
        texts(&k.rows_at(&[STORIES_AT], 0, "")),
        ["DEMO-1  Add a fake refund endpoint", "Help"]
    );

    // An Issei that turns the verb down (clap's usage error): nothing.
    let (k, _) = stories_mine(Some((2, UNKNOWN_FLAG)));
    assert_eq!(
        texts(&k.rows_at(&[STORIES_AT], 0, "")),
        ["DEMO-1  Add a fake refund endpoint", "Help"]
    );
}

#[test]
fn typing_filters_the_stored_and_jira_rows_together_and_a_key_or_at_who_leads() {
    let (mut k, f) = fake_with(false, "issei 3.1.0\n");
    *f.stories.lock().unwrap() = Some(PAY_STORIES);
    *f.mine.lock().unwrap() = Some((0, PAY_MINE));
    level(&mut k, &[STORIES_AT]);
    mine_in(&mut k);
    assert_eq!(
        texts(&k.rows_at(&[STORIES_AT], 0, "")),
        [
            "PAY-1  Refund webhook retries",
            "DEMO-1  Add a fake refund endpoint",
            "PAY-7  Payout report totals",
            "OPS-3  Rotate the queue keys",
            "Help",
        ]
    );
    assert_eq!(
        texts(&typed(&mut k, "PAY")),
        [
            "PAY-1  Refund webhook retries",
            "PAY-7  Payout report totals"
        ]
    );
    // The hint counts: `review` is OPS-3's status.
    assert_eq!(
        texts(&typed(&mut k, "review")),
        ["OPS-3  Rotate the queue keys"]
    );
    // A typed key and @who still come first.
    assert_eq!(
        texts(&typed(&mut k, "pay-7")),
        ["Add story PAY-7", "PAY-7  Payout report totals"]
    );
    assert_eq!(
        texts(&typed(&mut k, "@me"))[0],
        "Find @me's open Jira issues"
    );
    assert_eq!(mine_finds(&f), 1, "typing asked nothing");
}

#[test]
fn issei_1_5_stories_is_as_before() {
    let (mut k, f) = fake();
    let rows = level(&mut k, &[STORIES_AT]);
    std::thread::sleep(Duration::from_millis(20));
    k.visit(&[STORIES_AT], "", &waker());
    assert_eq!(texts(&rows), ["DEMO-1  Add a fake refund endpoint", "Help"]);
    assert_eq!(mine_finds(&f) + finds(&f), 0);
    assert!(!k.mine_waiting());
}

// ───────── 3.47.0: the editor route (Issei's editor is not Kludge) ─────────

/// A scratch place for one editor-route test: the two projects' roots,
/// a fake editor (a shell script under the temp dir that records its
/// argv and the folder it ran in, one file per start, so two started at
/// once never mix; never the real one) and its records. Removed on
/// drop.
struct EditorScratch {
    dir: PathBuf,
    shop: PathBuf,
    web: PathBuf,
    record: PathBuf,
}

impl EditorScratch {
    fn new(tag: &str) -> EditorScratch {
        let dir =
            std::env::temp_dir().join(format!("pluck-test-editor-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (shop, web, bin) = (dir.join("demo-shop"), dir.join("demo-web"), dir.join("bin"));
        for d in [&shop, &web, &bin] {
            std::fs::create_dir_all(d).unwrap();
        }
        let record = dir.join("starts");
        std::fs::create_dir_all(&record).unwrap();
        for name in ["code", "nvim"] {
            let f = bin.join(name);
            std::fs::write(
                &f,
                format!(
                    "#!/bin/sh\nf='{}'/$$\n{{ printf 'cwd=%s\\n' \"$(pwd -P)\"; for a in \"$@\"; do printf 'arg=%s\\n' \"$a\"; done; printf 'end\\n'; }} > \"$f.part\" && mv \"$f.part\" \"$f\"\n",
                    record.display()
                ),
            )
            .unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        EditorScratch {
            dir,
            shop,
            web,
            record,
        }
    }

    /// The fake editor called `name` (`code`, `nvim`).
    fn editor(&self, name: &str) -> String {
        self.dir
            .join("bin")
            .join(name)
            .to_string_lossy()
            .into_owned()
    }

    /// The debug list with the projects' roots here.
    fn list(&self) -> &'static str {
        let l = LIST_DEBUG
            .replace("/Users/me/src/demo-shop", &self.shop.to_string_lossy())
            .replace("/Users/me/src/demo-web", &self.web.to_string_lossy());
        Box::leak(l.into_boxed_str())
    }

    /// Each start of the fake editor so far: (the folder it ran in, its
    /// argv after the program).
    fn starts(&self) -> Vec<(PathBuf, Vec<String>)> {
        let mut text = String::new();
        for e in std::fs::read_dir(&self.record)
            .into_iter()
            .flatten()
            .flatten()
        {
            if e.path().extension().is_none() {
                text.push_str(&std::fs::read_to_string(e.path()).unwrap_or_default());
            }
        }
        let mut out = Vec::new();
        let mut cur: Option<(PathBuf, Vec<String>)> = None;
        for l in text.lines() {
            if let Some(c) = l.strip_prefix("cwd=") {
                cur = Some((PathBuf::from(c), Vec::new()));
            } else if let Some(a) = l.strip_prefix("arg=") {
                if let Some(c) = cur.as_mut() {
                    c.1.push(a.to_string());
                }
            } else if l == "end" {
                out.extend(cur.take());
            }
        }
        out
    }

    /// The starts once there are `n` (3 s at most), then a little longer
    /// to see no more come.
    fn starts_after(&self, n: usize) -> Vec<(PathBuf, Vec<String>)> {
        let t = Instant::now();
        while self.starts().len() < n && t.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(200));
        self.starts()
    }
}

impl Drop for EditorScratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The folder as `pwd -P` says it (macOS: /var is /private/var).
fn real(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap()
}

/// `debug_source` (Issei 4.2.0) over the scratch's projects, with Issei's
/// settings and its `debug attach-config` answers set (None: none).
fn editor_source(
    s: &EditorScratch,
    tag: &str,
    settings: Option<Vec<(&str, String)>>,
    attach: Option<Vec<(&str, (i32, String))>>,
) -> (IsseiSource, Arc<Fake>, Arc<crate::ply::tests::FakePly>) {
    let (mut k, f, p) = with_ply("issei 4.2.0\n", "ply 3.5.0\n", PLY_LS);
    *f.list.lock().unwrap() = Some(s.list());
    *f.settings.lock().unwrap() =
        settings.map(|v| v.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
    *f.attach.lock().unwrap() =
        attach.map(|v| v.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
    k.kludge = Some((
        PathBuf::from("/x/kludge"),
        Arc::new(KludgeVersion("kludge 8.0.0")),
    ));
    *k.kludge_version.lock().unwrap() = None;
    k.debug_alive = Duration::from_secs(60);
    k.events_dir = Some(scratch_events(&format!("editor-{tag}")));
    settle(&mut k, &[2], |k| {
        !loading(k, &[2]) && k.debug_gate() != Err(debug::CHECKING.to_string())
    });
    (k, f, p)
}

/// Issei's settings for the fake (None: an Issei without the verb).
type IsseiSettings = Option<Vec<(&'static str, String)>>;

/// Issei's editor `command` with these settings (open on debug, a
/// terminal app); its args `--wait {files}`, as Issei's default for a
/// GUI editor.
fn editor_settings(command: &str, open: bool, terminal: bool) -> IsseiSettings {
    Some(vec![
        ("editor-command", command.to_string()),
        ("editor-args", "--wait {files}".into()),
        ("open-editor-on-debug", open.to_string()),
        ("editor-is-a-terminal-app", terminal.to_string()),
    ])
}

/// A VS Code attach configuration as Issei 4.2.0 writes one.
fn vscode_config(app: &str, adapter: &str, port: u16, cwd: &str) -> serde_json::Value {
    if adapter == "debugpy" {
        serde_json::json!({"name": format!("Attach {app} (issei)"), "type": "debugpy",
            "request": "attach", "connect": {"host": "127.0.0.1", "port": port},
            "pathMappings": [{"localRoot": cwd, "remoteRoot": cwd}], "justMyCode": false})
    } else {
        serde_json::json!({"name": format!("Attach {app} (issei)"), "type": "node",
            "request": "attach", "address": "127.0.0.1", "port": port, "cwd": cwd,
            "localRoot": cwd, "remoteRoot": cwd, "skipFiles": ["<node_internals>/**"]})
    }
}

/// One app of `debug attach-config --json`.
fn attach_entry(
    app: &str,
    adapter: &str,
    port: u16,
    cwd: &str,
    vscode: Option<&str>,
) -> serde_json::Value {
    serde_json::json!({"app": app, "adapter": adapter, "port": port, "pid": 41, "cwd": cwd,
        "listening": true, "config": vscode_config(app, adapter, port, cwd), "vscode": vscode})
}

/// `debug_ready` for `app` in `cwd`.
fn ready_in(app: &str, adapter: &str, port: u16, root: &Path, cwd: &Path) -> String {
    serde_json::json!({"type": "debug_ready", "app": app, "adapter": adapter, "port": port,
        "pid": 41, "root": root, "cwd": cwd, "launch_json": null,
        "config": format!("issei: {app}")})
    .to_string()
}

/// Issei's calls of a verb (`settings`, `debug`).
fn issei_calls(f: &Fake, verb: &str) -> Vec<Vec<String>> {
    calls(f).into_iter().filter(|c| c[0] == verb).collect()
}

/// No Kludge in any `ply run`.
fn no_kludge(p: &crate::ply::tests::FakePly) {
    assert!(
        ply_runs(p)
            .iter()
            .all(|c| !side_run(c) && !c.contains(&"/x/kludge".into())),
        "no Kludge: {:?}",
        ply_runs(p)
    );
}

const DETAILS_AT: &str = "(details: Ctrl+o on its Run row)";

fn s_(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

#[test]
fn the_editor_route_opens_no_kludge_and_says_where_to_attach_from_vs_code() {
    let s = EditorScratch::new("vscode");
    let (api, web) = (s.shop.join("api"), s.shop.join("web"));
    let attach = serde_json::json!([
        attach_entry(
            "api",
            "debugpy",
            5678,
            &api.to_string_lossy(),
            Some("Attach api")
        ),
        attach_entry("web", "node", 9229, &web.to_string_lossy(), None),
    ])
    .to_string();
    let (mut k, f, p) = editor_source(
        &s,
        "vscode",
        editor_settings(&s.editor("code"), true, false),
        Some(vec![("demo-shop", (0, attach))]),
    );
    debug_shop(&mut k);
    let (tab, events) = debug_tab(&p);
    // The route was read before the launch: one call for the editor,
    // then its args, open on debug and terminal.
    assert_eq!(
        issei_calls(&f, "settings"),
        [
            s_(&["settings", "get", "editor-command", "--json"]),
            s_(&["settings", "get", "editor-args", "--json"]),
            s_(&["settings", "get", "open-editor-on-debug", "--json"]),
            s_(&["settings", "get", "editor-is-a-terminal-app", "--json"]),
        ]
    );
    let dash = tab.iter().position(|a| a == "--").unwrap();
    assert_eq!(
        tab[dash + 1..dash + 6],
        ["/x/issei", "launch", "demo-shop", "--env", "local"],
        "the same launch"
    );
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        issei_calls(&f, "debug").is_empty(),
        "nothing asked before the apps settle"
    );
    issei_writes(&events, &format!("{PLANNED_SHOP}\n"));
    footer_until(
        &mut k,
        "debug - demo-shop: waiting for api, web (0 of 2 ready)",
    );
    issei_writes(
        &events,
        &format!(
            "{}\n{}\n",
            ready_in("api", "debugpy", 5678, &s.shop, &api),
            ready_in("web", "node", 9229, &s.shop, &web)
        ),
    );
    let want =
        format!("debug - demo-shop: 2 debuggers listening; attach from VS Code {DETAILS_AT}");
    let seen = footer_until(&mut k, "debuggers listening");
    assert!(seen.contains(&want), "{seen:?}");
    assert_eq!(
        issei_calls(&f, "debug"),
        [s_(&["debug", "attach-config", "demo-shop", "--json"])],
        "once, after they settled"
    );
    // The editor: once for the project, in its root, Issei's argv
    // (--wait dropped for a GUI editor, {files} the folder).
    let starts = s.starts_after(1);
    assert_eq!(
        starts,
        [(real(&s.shop), vec![s.shop.to_string_lossy().into_owned()])],
        "the fake editor's argv after its program, and its folder"
    );
    let row = debug_row(&mut k, "debug - demo-shop", |r| r.attach.is_some());
    assert_eq!(row.tag(), "running, attach from your editor");
    assert_eq!(row.hint(), "in Ply demo · tab 2 · pane 1");
    let d = ply_row_detail(&mut k, "debug - demo-shop");
    assert!(
        d.contains("\nAttach from VS Code: Pluck does not open Kludge (a debugger takes one client, and VS Code is Issei's editor).\n"),
        "{d}"
    );
    assert!(
        d.contains("\napi: debugpy on 127.0.0.1:5678\n  run \"Attach api\" in VS Code\n"),
        "{d}"
    );
    assert!(
        d.contains(
            "\nweb: node on 127.0.0.1:9229\n  paste this into .vscode/launch.json \"configurations\" (Ctrl+c copies it):\n    {\n      \"name\": \"Attach web (issei)\",\n"
        ),
        "{d}"
    );
    assert!(
        d.contains(&format!(
            "\nOpened VS Code at {}: {} {}\n",
            s.shop.display(),
            s.editor("code"),
            s.shop.display()
        )),
        "{d}"
    );
    // Ctrl+c in the detail copies web's configuration alone (api has one
    // of the owner's own to run).
    let paste = row.attach.as_ref().unwrap().paste.clone().unwrap();
    let back: serde_json::Value = serde_json::from_str(&paste).unwrap();
    assert_eq!(
        back,
        vscode_config("web", "node", 9229, &web.to_string_lossy())
    );
    assert!(crate::brand::said().contains(&format!("issei: {want}")));
    assert!(
        crate::brand::said()
            .contains("issei: debug - demo-shop: attach configurations of demo-shop: 2")
    );
    no_kludge(&p);
    issei_writes(&events, "{\"type\":\"down\"}\n");
    file_goes(&events);
    let row = debug_row(&mut k, "debug - demo-shop", |r| r.over);
    assert_eq!(row.tag(), "ended");
    assert_eq!(s.starts().len(), 1, "once per project per run");
    no_kludge(&p);
    let _ = std::fs::remove_dir_all(k.events_dir.clone().unwrap());
}

/// A profile over demo-shop's api and demo-web: one attach-config and
/// one editor per project, each in its own root.
const PROFILE_BOTH: &str = r#"[{"apps":[{"app":"api","project":"demo-shop"},{"app":"demo-web","project":"demo-web"}],"created_at":"2026-12-08T00:00:00Z","env":"local","mode":"run","name":"both"}]"#;

#[test]
fn a_profile_over_two_projects_opens_the_editor_once_in_each_root() {
    let s = EditorScratch::new("profile");
    let api = s.shop.join("api");
    let shop_attach = serde_json::json!([attach_entry(
        "api",
        "debugpy",
        5678,
        &api.to_string_lossy(),
        None
    )])
    .to_string();
    let web_attach = serde_json::json!([attach_entry(
        "demo-web",
        "node",
        9229,
        &s.web.to_string_lossy(),
        None
    )])
    .to_string();
    let (mut k, f, p) = editor_source(
        &s,
        "profile",
        editor_settings(&s.editor("code"), true, false),
        Some(vec![
            ("demo-shop", (0, shop_attach)),
            ("demo-web", (0, web_attach)),
        ]),
    );
    *f.profiles.lock().unwrap() = Some(PROFILE_BOTH);
    k.reload(&[2]);
    settle(&mut k, &[2], |k| !loading(k, &[2]));
    let r = run_row(&mut k, "both");
    assert_eq!(k.debug(node_of_row(&r), &waker()), DebugGo::Choose);
    let rows = level(&mut k, &[2, CHOOSE]);
    assert_eq!(texts(&rows), ["demo-shop/api", "demo-web/demo-web"]);
    let Action::Issei(Op::DebugStart { row }) = k.activate(&rows[0]) else {
        panic!("Enter starts")
    };
    assert_eq!(k.debug_start(row, &waker()), DebugGo::Started);
    let (_, events) = debug_tab(&p);
    let planned = r#"{"type":"planned","apps":[{"app":"demo-shop/api","mode":"debug","adapter":"debugpy"},{"app":"demo-web/demo-web","mode":"debug","adapter":"node"}]}"#;
    issei_writes(
        &events,
        &format!(
            "{planned}\n{}\n{}\n",
            ready_in("demo-shop/api", "debugpy", 5678, &s.shop, &api),
            ready_in("demo-web/demo-web", "node", 9229, &s.web, &s.web)
        ),
    );
    let seen = footer_until(&mut k, "debuggers listening");
    assert!(
        seen.contains(&format!(
            // 3.49.0: a profile's tab is named by its name.
            "debug - both: 2 debuggers listening; attach from VS Code {DETAILS_AT}"
        )),
        "{seen:?}"
    );
    assert_eq!(
        issei_calls(&f, "debug"),
        [
            s_(&["debug", "attach-config", "demo-shop", "--json"]),
            s_(&["debug", "attach-config", "demo-web", "--json"]),
        ]
    );
    let mut starts = s.starts_after(2);
    starts.sort();
    let mut want = vec![
        (real(&s.shop), vec![s.shop.to_string_lossy().into_owned()]),
        (real(&s.web), vec![s.web.to_string_lossy().into_owned()]),
    ];
    want.sort();
    assert_eq!(starts, want, "twice, each in its project's root");
    let d = ply_row_detail(&mut k, "debug - both");
    assert!(
        d.contains("\ndemo-shop/api: debugpy on 127.0.0.1:5678\n  paste this"),
        "{d}"
    );
    assert!(
        d.contains("\ndemo-web/demo-web: node on 127.0.0.1:9229\n  paste this"),
        "{d}"
    );
    let paste = debug_row(&mut k, "debug - both", |r| r.attach.is_some())
        .attach
        .unwrap()
        .paste
        .unwrap();
    assert!(
        paste.contains("\"Attach api (issei)\"") && paste.contains("\"Attach demo-web (issei)\"")
    );
    no_kludge(&p);
    issei_writes(&events, "{\"type\":\"down\"}\n");
    file_goes(&events);
    let _ = std::fs::remove_dir_all(k.events_dir.clone().unwrap());
}

/// demo-web (one app, debugged at once): the launch, then `lines`.
fn debug_web(k: &mut IsseiSource, p: &crate::ply::tests::FakePly, lines: &str) -> PathBuf {
    let r = run_row(k, "demo-web");
    assert_eq!(k.debug(node_of_row(&r), &waker()), DebugGo::Started);
    let (_, events) = debug_tab(p);
    issei_writes(&events, lines);
    events
}

#[test]
fn open_editor_on_debug_off_starts_nothing_and_a_terminal_editor_opens_left_of_issei() {
    // VS Code with open on debug off: told, nothing started.
    let s = EditorScratch::new("off");
    let ready = ready_in("demo-web", "node", 9229, &s.web, &s.web);
    let attach = serde_json::json!([attach_entry(
        "demo-web",
        "node",
        9229,
        &s.web.to_string_lossy(),
        None
    )])
    .to_string();
    let (mut k, _f, p) = editor_source(
        &s,
        "off",
        editor_settings(&s.editor("code"), false, false),
        Some(vec![("demo-web", (0, attach.clone()))]),
    );
    let events = debug_web(&mut k, &p, &format!("{PLANNED_WEB}\n{ready}\n"));
    let seen = footer_until(&mut k, "debugger listening");
    assert!(
        seen.contains(&format!(
            "debug - demo-web: 1 debugger listening; attach from VS Code {DETAILS_AT}"
        )),
        "{seen:?}"
    );
    assert!(s.starts_after(1).is_empty(), "open editor on debug is off");
    let d = ply_row_detail(&mut k, "debug - demo-web");
    assert!(!d.contains("Opened"), "{d}");
    no_kludge(&p);
    issei_writes(&events, "{\"type\":\"down\"}\n");
    file_goes(&events);
    let _ = std::fs::remove_dir_all(k.events_dir.clone().unwrap());
    // 3.48.0, the user's rule: a terminal editor (nvim) is the Ply
    // terminal's, as Kludge is: 3.52.0 left of Issei (3.50.0: a tab of its
    // own), at the project's root; never started detached, never Kludge.
    // Open on debug off: the tab holds the editor anyway.
    let s = EditorScratch::new("nvim");
    let ready = ready_in("demo-web", "node", 9229, &s.web, &s.web);
    let nvim = s.editor("nvim");
    let (mut k, _f, p) = editor_source(
        &s,
        "nvim",
        editor_settings(&nvim, false, true),
        Some(vec![("demo-web", (0, attach))]),
    );
    let events = debug_web(&mut k, &p, &format!("{PLANNED_WEB}\n{ready}\n"));
    let want = format!(
        "debug - demo-web: nvim opened left of Issei; attach from it: debuggers listening on demo-web 127.0.0.1:9229 {DETAILS_AT}"
    );
    let seen = footer_until(&mut k, "attach from it");
    assert!(seen.contains(&want), "{seen:?}");
    assert!(
        s.starts_after(1).is_empty(),
        "a terminal editor is never started detached"
    );
    let runs = ply_runs(&p);
    let left: Vec<&Vec<String>> = runs.iter().filter(|c| side_run(c)).collect();
    assert_eq!(left.len(), 1, "one editor pane: {runs:?}");
    let (tab, _) = debug_tab(&p);
    let cwd_at = tab.iter().position(|a| a == "--cwd").unwrap();
    let root = tab[cwd_at + 1].clone();
    let dash = left[0].iter().position(|a| a == "--").unwrap();
    assert_eq!(
        left[0][..14],
        [
            "run",
            "issei",
            "--split",
            "left",
            "--size",
            "65%",
            "--at",
            "1",
            "--at-title",
            "debug - demo-web",
            "--cwd",
            &root,
            "--title",
            "editor: demo-web"
        ]
    );
    splits_only_the_debug_tab(&p);
    assert_eq!(
        left[0][dash + 1..],
        [nvim.clone(), "--wait".into(), root.clone()],
        "Issei's argv for the editor (a terminal one keeps --wait), in the root"
    );
    assert!(
        !left[0].contains(&"--keep".into()),
        "the editor's pane goes when it is quit"
    );
    let d = ply_row_detail(&mut k, "debug - demo-web");
    assert!(
        d.contains("\nnvim is a terminal app (Issei's editor-is-a-terminal-app): Pluck opened it left of Issei: "),
        "{d}"
    );
    assert!(d.contains("Attach from nvim:"), "{d}");
    assert!(crate::brand::said().contains(&format!("issei: {want}")));
    assert!(
        runs.iter().all(|c| !c.contains(&"/x/kludge".into())),
        "no Kludge: {runs:?}"
    );
    issei_writes(&events, "{\"type\":\"down\"}\n");
    file_goes(&events);
    let _ = std::fs::remove_dir_all(k.events_dir.clone().unwrap());
}

#[test]
fn an_issei_without_attach_config_gives_the_ports_from_its_events() {
    let s = EditorScratch::new("old");
    let ready = ready_in("demo-web", "node", 9229, &s.web, &s.web);
    let (mut k, f, p) = editor_source(
        &s,
        "old",
        editor_settings(&s.editor("code"), false, false),
        None,
    );
    let events = debug_web(&mut k, &p, &format!("{PLANNED_WEB}\n{ready}\n"));
    let seen = footer_until(&mut k, "debugger listening");
    assert!(
        seen.contains(&format!(
            "debug - demo-web: 1 debugger listening; attach from VS Code {DETAILS_AT}"
        )),
        "{seen:?}"
    );
    assert_eq!(issei_calls(&f, "debug").len(), 1, "asked, refused");
    let d = ply_row_detail(&mut k, "debug - demo-web");
    assert!(
        d.contains(&format!(
            "\ndemo-web: node on 127.0.0.1:9229 (in {})\n",
            s.web.display()
        )),
        "{d}"
    );
    assert!(
        d.contains("\nNo attach configuration from Issei for demo-web (issei debug attach-config: this Issei has no such verb (Issei 4.2.0 has it)): attach to the ports above from VS Code.\n"),
        "{d}"
    );
    let row = debug_row(&mut k, "debug - demo-web", |r| r.attach.is_some());
    assert_eq!(row.attach.clone().unwrap().paste, None, "nothing to paste");
    assert_eq!(row.tag(), "running, attach from your editor");
    no_kludge(&p);
    issei_writes(&events, "{\"type\":\"down\"}\n");
    file_goes(&events);
    let _ = std::fs::remove_dir_all(k.events_dir.clone().unwrap());
}

/// Kludge as Issei's editor, at any path; no editor; the setting not
/// known or the verb not known (an older Issei); Pluck's `debug_editor`
/// set to kludge: the Kludge route, the same argv as before, nothing
/// asked of `debug attach-config`.
#[test]
fn kludge_no_editor_or_an_unreadable_setting_keeps_the_kludge_route() {
    let s = EditorScratch::new("kludge");
    let cases: Vec<(&str, IsseiSettings, &str)> = vec![
        ("kludge", editor_settings("kludge", true, true), "auto"),
        ("kl", editor_settings("/x/kl", true, true), "auto"),
        ("unset", editor_settings("", true, false), "auto"),
        ("unknown-key", Some(Vec::new()), "auto"),
        ("old-issei", None, "auto"),
        (
            "forced",
            editor_settings(&s.editor("code"), true, false),
            "kludge",
        ),
    ];
    for (tag, settings, over) in cases {
        let (mut k, f, p) = editor_source(&s, &format!("kludge-{tag}"), settings, Some(Vec::new()));
        k.set_debug_editor(over);
        let ready = ready_in("demo-web", "node", 9229, &s.web, &s.web);
        let events = debug_web(&mut k, &p, &format!("{PLANNED_WEB}\n{ready}\n"));
        status_with(&mut k, "kludge: demo-web: attached");
        let kludge = ply_runs(&p).into_iter().find(|c| side_run(c)).unwrap();
        let dash = kludge.iter().position(|a| a == "--").unwrap();
        let web = s.web.to_string_lossy().into_owned();
        assert_eq!(
            kludge[..dash],
            [
                "run",
                "issei",
                "--split",
                "left",
                "--size",
                "65%",
                "--at",
                "1",
                "--at-title",
                "debug - demo-web",
                "--cwd",
                &web,
                "--title",
                "kludge: demo-web",
                "--json"
            ],
            "{tag}"
        );
        assert_eq!(
            kludge[dash + 1..],
            [
                "/x/kludge",
                "debug",
                "--set",
                "demo-web",
                "--app",
                &format!("demo-web={web}:9229:node")
            ],
            "{tag}"
        );
        assert!(issei_calls(&f, "debug").is_empty(), "{tag}");
        let asked = issei_calls(&f, "settings");
        if over == "kludge" {
            assert!(asked.is_empty(), "debug_editor kludge asks Issei nothing");
        } else {
            assert_eq!(
                asked,
                [s_(&["settings", "get", "editor-command", "--json"])],
                "{tag}: one call"
            );
        }
        assert!(s.starts().is_empty(), "{tag}");
        let row = debug_row(&mut k, "debug - demo-web", |_| true);
        assert!(row.attach.is_none() && row.editor.is_none(), "{tag}");
        issei_writes(&events, "{\"type\":\"down\"}\n");
        file_goes(&events);
        let _ = std::fs::remove_dir_all(k.events_dir.clone().unwrap());
    }
}

#[test]
fn the_editor_route_still_reports_a_failed_launch() {
    let s = EditorScratch::new("fail");
    let (mut k, f, p) = editor_source(
        &s,
        "fail",
        editor_settings(&s.editor("code"), true, false),
        Some(Vec::new()),
    );
    let fail = r#"{"type":"fail","app":"demo-web","reason":"pre-flight: no node_modules (npm install)","tail":["npm ERR! missing script: dev","API_KEY=********"]}"#;
    let events = debug_web(
        &mut k,
        &p,
        &format!("{PLANNED_WEB}\n{fail}\n{{\"type\":\"down\"}}\n"),
    );
    let seen = footer_until(&mut k, "the launch failed");
    assert!(
        seen.contains(&"debug - demo-web: the launch failed: demo-web: pre-flight: no node_modules (npm install) (its last 2 lines: Ctrl+o on its Run row)".to_string()),
        "{seen:?}"
    );
    file_goes(&events);
    let row = debug_row(&mut k, "debug - demo-web", |r| r.failed.is_some());
    assert_eq!(row.tag(), "failed");
    let d = ply_row_detail(&mut k, "debug - demo-web");
    assert!(
        d.contains("  npm ERR! missing script: dev\n  API_KEY=********\n"),
        "{d}"
    );
    assert!(issei_calls(&f, "debug").is_empty(), "nothing to attach to");
    assert!(
        s.starts_after(1).is_empty(),
        "no editor for a failed launch"
    );
    no_kludge(&p);
    let _ = std::fs::remove_dir_all(k.events_dir.clone().unwrap());
}

#[test]
fn the_editor_route_after_quiet_gives_the_ready_apps_and_names_the_rest() {
    let s = EditorScratch::new("partial");
    let api = s.shop.join("api");
    let attach = serde_json::json!([
        attach_entry(
            "api",
            "debugpy",
            5678,
            &api.to_string_lossy(),
            Some("Attach api")
        ),
        attach_entry(
            "web",
            "node",
            9229,
            &s.shop.join("web").to_string_lossy(),
            None
        ),
    ])
    .to_string();
    let (mut k, f, p) = editor_source(
        &s,
        "partial",
        editor_settings(&s.editor("code"), true, false),
        Some(vec![("demo-shop", (0, attach))]),
    );
    k.debug_quiet = Duration::from_millis(1500);
    debug_shop(&mut k);
    let (_, events) = debug_tab(&p);
    issei_writes(
        &events,
        &format!(
            "{PLANNED_SHOP}\n{}\n",
            ready_in("api", "debugpy", 5678, &s.shop, &api)
        ),
    );
    footer_until(&mut k, "debug - demo-shop: waiting for web (1 of 2 ready)");
    let seen = footer_until(&mut k, "debugger listening");
    assert!(
        seen.contains(&"debug - demo-shop: stopped waiting: web never reported in 1 s".to_string()),
        "{seen:?}"
    );
    assert!(
        seen.contains(&format!(
            "debug - demo-shop: 1 debugger listening, not ready: web; attach from VS Code {DETAILS_AT}"
        )),
        "{seen:?}"
    );
    let row = debug_row(&mut k, "debug - demo-shop", |r| r.attach.is_some());
    assert_eq!(
        row.tag(),
        "running, attach from your editor (not ready: web)"
    );
    assert!(row.failed.is_none());
    let d = ply_row_detail(&mut k, "debug - demo-shop");
    assert!(
        d.contains("\napi: debugpy on 127.0.0.1:5678\n  run \"Attach api\" in VS Code\n"),
        "{d}"
    );
    assert!(!d.contains("\nweb: node"), "only the ready ones: {d}");
    assert!(
        d.contains("\nNot ready:\n  web: never reported in 1 s\n"),
        "{d}"
    );
    assert_eq!(
        row.attach.clone().unwrap().paste,
        None,
        "api has the owner's own config"
    );
    assert_eq!(issei_calls(&f, "debug").len(), 1);
    assert_eq!(s.starts_after(1).len(), 1);
    no_kludge(&p);
    issei_writes(&events, "{\"type\":\"down\"}\n");
    file_goes(&events);
    let _ = std::fs::remove_dir_all(k.events_dir.clone().unwrap());
}

#[test]
fn the_editor_route_with_none_ready_says_nothing_to_attach_to() {
    let s = EditorScratch::new("none");
    let (mut k, f, p) = editor_source(
        &s,
        "none",
        editor_settings(&s.editor("code"), true, false),
        Some(Vec::new()),
    );
    k.debug_quiet = Duration::from_millis(300);
    debug_shop(&mut k);
    let (_, events) = debug_tab(&p);
    issei_writes(&events, &format!("{PLANNED_SHOP}\n"));
    let seen = footer_until(&mut k, "nothing to attach to");
    assert!(
        seen.contains(
            &"debug - demo-shop: nothing to attach to: no debugger is listening (api: never reported in 300 ms; web: never reported in 300 ms)"
                .to_string()
        ),
        "{seen:?}"
    );
    let row = debug_row(&mut k, "debug - demo-shop", |r| r.failed.is_some());
    assert_eq!(row.tag(), "running, nothing to attach to");
    assert!(issei_calls(&f, "debug").is_empty());
    assert!(s.starts_after(1).is_empty());
    no_kludge(&p);
    issei_writes(&events, "{\"type\":\"down\"}\n");
    file_goes(&events);
    let _ = std::fs::remove_dir_all(k.events_dir.clone().unwrap());
}

// ───────── 3.48.0: the project's own envs, the twin guard (Issei 6.0.0) ─────────

const LIST_ENVS: &str = include_str!("../testdata/issei-6.0-spec-list-envs.json");
const PROFILES_ENVS: &str = include_str!("../testdata/issei-6.0-spec-profile-list-envs.json");

/// Issei 6.0.0, Kludge `kludge`, Ply 3.5.0, `LIST_ENVS` and its profiles,
/// Run loaded and every version read.
fn envs_source(
    kludge: &'static str,
    tag: &str,
) -> (IsseiSource, Arc<Fake>, Arc<crate::ply::tests::FakePly>) {
    let (mut k, f, p) = with_ply("issei 6.0.0\n", "ply 3.5.0\n", PLY_LS);
    *f.list.lock().unwrap() = Some(LIST_ENVS);
    *f.profiles.lock().unwrap() = Some(PROFILES_ENVS);
    k.kludge = Some((PathBuf::from("/x/kludge"), Arc::new(KludgeVersion(kludge))));
    *k.kludge_version.lock().unwrap() = None;
    k.debug_alive = Duration::from_secs(60);
    k.events_dir = Some(scratch_events(tag));
    settle(&mut k, &[2], |k| {
        !loading(k, &[2]) && k.debug_gate() != Err(debug::CHECKING.to_string())
    });
    (k, f, p)
}

fn env_tag(r: &Row) -> String {
    tag_of(r).split(" · ").next().unwrap_or("").to_string()
}

#[test]
fn a_projects_own_envs_are_cycled_and_launched_with() {
    let (mut k, _f, _p) = envs_source("kludge 8.15.0", "envs");
    let r = run_row(&mut k, "adapt");
    assert_eq!(env_tag(&r), "local");
    let id = id_of(&r);
    assert_eq!(k.cycle_env(id, false).as_deref(), Some("adapt: dit"));
    assert_eq!(k.cycle_env(id, false).as_deref(), Some("adapt: xq1"));
    assert_eq!(
        k.cycle_env(id, false).as_deref(),
        Some("adapt: prod (Enter asks twice)")
    );
    assert_eq!(k.cycle_env(id, false).as_deref(), Some("adapt: local"));
    assert_eq!(
        k.cycle_env(id, true).as_deref(),
        Some("adapt: prod (Enter asks twice)")
    );
    assert_eq!(k.cycle_env(id, true).as_deref(), Some("adapt: xq1"));
    // Run (Enter) launches in the env on the row, by its real name.
    let n = node_of_row(&run_row(&mut k, "adapt"));
    let item = k.launch_item(n, false).unwrap();
    assert_eq!(
        k.launch_args(&item).unwrap(),
        ["launch", "adapt", "--env", "xq1", "--mode", "run"]
    );
    // A project Issei gives no `envs` for: the four, as before.
    let p = run_row(&mut k, "plain");
    let pid = id_of(&p);
    assert_eq!(k.cycle_env(pid, false).as_deref(), Some("plain: dev"));
    assert_eq!(k.cycle_env(pid, false).as_deref(), Some("plain: qa"));
    // A name that is not one of plain's (kept by hand): local.
    k.envs.insert("issei:plain".into(), "xq1".into());
    assert_eq!(env_tag(&run_row(&mut k, "plain")), "local");
    // A profile saved on `xq1` parses, starts on it and launches as saved.
    let pr = run_row(&mut k, "adapt-xq1");
    assert_eq!(env_tag(&pr), "xq1");
    let n = node_of_row(&pr);
    let own = k.launch_item(n, false).unwrap();
    assert_eq!(
        k.launch_args(&own).unwrap(),
        ["launch", "--profile", "adapt-xq1"]
    );
    assert_eq!(
        k.cycle_env(id_of(&pr), false).as_deref(),
        Some("adapt-xq1: prod (Enter asks twice)")
    );
}

#[test]
fn profiles_with_any_env_name_parse() {
    let all = parse::profiles(PROFILES_ENVS).unwrap();
    assert_eq!(
        all.iter().map(|p| p.env.as_str()).collect::<Vec<_>>(),
        ["xq1", "dit"]
    );
    let list = parse::projects(LIST_ENVS).unwrap();
    assert_eq!(list[0].env_names(), ["local", "dit", "xq1", "prod"]);
    assert_eq!(list[1].env_names(), ["local", "dev", "qa", "prod"]);
}

/// Debug of a project whose list still has the launch.json config as a
/// second app (a store Issei 6.0.0 did not fold): debugged once, the
/// twin left out of the launch (`--apps`), said in the log; the env on
/// the row goes to Issei by its real name. A profile holding both is
/// refused, nothing started.
#[test]
fn a_program_listed_twice_is_debugged_once() {
    let (mut k, f, p) = envs_source("kludge 8.15.0", "twin");
    let r = run_row(&mut k, "adapt");
    k.cycle_env(id_of(&r), false); // dit
    k.cycle_env(id_of(&r), false); // xq1
    let r = run_row(&mut k, "adapt");
    // One app left: no chooser, the launch at once.
    assert_eq!(k.debug(node_of_row(&r), &waker()), DebugGo::Started);
    let (tab, events) = debug_tab(&p);
    let dash = tab.iter().position(|a| a == "--").unwrap();
    assert!(tab[..dash].contains(&"--keep".to_string()), "{tab:?}");
    assert_eq!(
        tab[dash + 1..],
        [
            "/x/issei",
            "launch",
            "adapt",
            "--env",
            "xq1",
            "--apps",
            "adaptcli",
            "--mode",
            "debug",
            "--force",
            "--events",
            events.to_str().unwrap()
        ]
    );
    let said = crate::brand::said();
    assert!(
        said.contains("debug - adapt: debug-server-py runs the same program as adaptcli; debugging it once, debug-server-py left out"),
        "{said}"
    );
    issei_writes(&events, "{\"type\":\"down\"}\n");
    file_goes(&events);
    // The profile with both: refused, nothing run.
    let before = (calls(&f).len(), ply_runs(&p).len());
    let pr = run_row(&mut k, "adapt-both");
    assert_eq!(k.debug(node_of_row(&pr), &waker()), DebugGo::Wait);
    assert_eq!(
        k.take_status().as_deref(),
        Some(
            "debug - adapt-both: not started: debug-server-py runs the same program as adaptcli; take one out of the profile in Issei"
        )
    );
    assert_eq!((calls(&f).len(), ply_runs(&p).len()), before);
    let _ = std::fs::remove_dir_all(k.events_dir.clone().unwrap());
}

/// Kludge 8.15.0 gets the entry file Issei sends; an older one the same
/// argv as before.
#[test]
fn the_entry_file_reaches_kludge_8_15_only() {
    for (kludge, want_entry) in [("kludge 8.15.0", true), ("kludge 8.14.0", false)] {
        let (mut k, _f, p) = envs_source(kludge, "entry");
        let r = run_row(&mut k, "plain");
        assert_eq!(k.debug(node_of_row(&r), &waker()), DebugGo::Started);
        let (_, events) = debug_tab(&p);
        issei_writes(
            &events,
            "{\"type\":\"planned\",\"apps\":[{\"app\":\"web\",\"mode\":\"debug\",\"adapter\":\"node\"}]}\n\
             {\"type\":\"debug_ready\",\"app\":\"web\",\"adapter\":\"node\",\"port\":9229,\"cwd\":\"/Users/me/src/plain\",\"entry\":\"/Users/me/src/plain/server.js\"}\n",
        );
        let t = Instant::now();
        let kl = loop {
            if let Some(c) = ply_runs(&p).into_iter().find(|c| side_run(c)) {
                break c;
            }
            assert!(t.elapsed() < Duration::from_secs(2), "Kludge never opened");
            std::thread::sleep(Duration::from_millis(5));
        };
        let dash = kl.iter().position(|a| a == "--").unwrap();
        let mut want = vec![
            "/x/kludge",
            "debug",
            "--set",
            "plain",
            "--app",
            "web=/Users/me/src/plain:9229:node",
        ];
        if want_entry {
            want.extend(["--entry", "web=/Users/me/src/plain/server.js"]);
        }
        assert_eq!(kl[dash + 1..], want, "{kludge}");
        issei_writes(&events, "{\"type\":\"down\"}\n");
        file_goes(&events);
        let _ = std::fs::remove_dir_all(k.events_dir.clone().unwrap());
    }
}

// ───────── 3.49.0: Run works like Debug; Sync dependencies ─────────

/// Session `issei` with the tab `run - demo-shop`, its one pane `pane`
/// running `process` (`ply`: held by `--keep`, its run ended).
fn ls_issei(tabs: &[(&str, u64, &str)]) -> String {
    let tabs: Vec<serde_json::Value> = tabs
        .iter()
        .enumerate()
        .map(|(i, (title, pane, process))| {
            serde_json::json!({"active": i == 0, "index": i, "name": title, "panes": [
                {"cwd": "/Users/me/src/demo-shop", "focused": true, "id": pane, "idle": false,
                 "index": 1, "name": title, "process": process, "title": ""}]})
        })
        .collect();
    serde_json::json!([{"last_used": 1765360000, "live": true, "name": "issei",
        "tabs": tabs, "windows_open": 1}])
    .to_string()
}

/// The `ply run` calls so far.
fn ply_runs_of(ply: &crate::ply::tests::FakePly) -> Vec<Vec<String>> {
    ply.calls().into_iter().filter(|c| c[0] == "run").collect()
}

/// Enter on demo-shop's Run row with Ply 3.23.0 and `ls`.
fn enter_shop(ls: &str, after: Option<String>) -> (IsseiSource, Arc<crate::ply::tests::FakePly>) {
    let fake = crate::ply::tests::FakePly::new("ply 3.23.0\n", ls);
    *fake.ls_after_run.lock().unwrap() = after;
    let (mut k, _f, ply) = with_fake_ply("issei 1.5.0\n", fake);
    let row = shop(&mut k);
    let Action::Issei(Op::Launch {
        row: r,
        test: false,
    }) = k.activate(&row)
    else {
        panic!("Enter launches the row")
    };
    assert_eq!(k.launch_row(r, false, &waker()), RowLaunch::InPly);
    (k, ply)
}

/// The user's "maybe we just follow what debug does": Enter on a Run row
/// with no tab of it yet makes one in session `issei` (Ply makes the
/// session when it is missing, adds a tab when it is there: the same
/// call), named `run - <name>` and its pane kept when the run ends; the
/// launch carries `--force`. No question asked first.
#[test]
fn run_makes_its_tab_in_session_issei_with_one_enter() {
    let (mut k, ply) = enter_shop(&ls_issei(&[("debug - demo-web", 3, "issei")]), None);
    status_with(&mut k, "running in Ply");
    let runs = ply_runs_of(&ply);
    assert_eq!(runs.len(), 1, "{runs:?}");
    let run: Vec<String> = runs[0]
        .iter()
        .filter(|a| *a != "--no-window")
        .cloned()
        .collect();
    let dash = run.iter().position(|a| a == "--").unwrap();
    let cwd = run.iter().position(|a| a == "--cwd").unwrap();
    assert_eq!(run[..4], ["run", "issei", "--new", "--tab"]);
    assert_eq!(
        run[cwd + 2..dash],
        [
            "--title",
            "run - demo-shop",
            "--tab-title",
            "run - demo-shop",
            "--keep",
            "--json"
        ]
    );
    assert_eq!(
        run[run.len() - 8..],
        [
            "/x/issei",
            "launch",
            "demo-shop",
            "--env",
            "local",
            "--mode",
            "run",
            "--force"
        ]
    );
    assert!(
        !run.contains(&"--tiling".to_string()),
        "one pane: no split kept"
    );
    // The row says so; no row of its own above Run.
    let rows = level(&mut k, &[2]);
    assert!(!texts(&rows).iter().any(|t| t.starts_with("run - ")));
    assert!(tag_of(&shop(&mut k)).starts_with("local · run: running "));
}

/// Its tab is there and its run ended (the pane `--keep` held): 3.50.0,
/// the new run opens a new tab, full size, and the old pane is closed
/// once it is open, so no dead panes pile up. (3.49.0 split the new run
/// beside the old pane in its tab until that pane went: a split on
/// screen.)
#[test]
fn run_again_opens_a_new_tab_and_closes_the_ended_pane() {
    let before = ls_issei(&[("run - demo-shop", 4, "ply")]);
    let after = ls_issei(&[
        ("run - demo-shop", 4, "ply"),
        ("run - demo-shop", 1, "issei"),
    ]);
    let (mut k, ply) = enter_shop(&before, Some(after));
    status_with(&mut k, "running in Ply");
    let runs = ply_runs_of(&ply);
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(
        runs[0][..8],
        [
            "run",
            "issei",
            "--new",
            "--tab",
            "--cwd",
            "/Users/me",
            "--title",
            "run - demo-shop"
        ]
    );
    never_split(&ply);
    let t = Instant::now();
    let close = crate::ply::close_args("issei", 4, "run - demo-shop", true);
    while !ply.calls().contains(&close) {
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", ply.calls());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        !ply.calls()
            .iter()
            .any(|c| c[0] == "close-pane" && c[1] == "1"),
        "the new run stays"
    );
}

/// Its tab runs it already (an earlier Pluck's run, or one started by
/// hand): Enter goes there and starts nothing, said in the footer; the
/// run is tracked from then on (its row's tag, Ctrl+k).
#[test]
fn run_on_a_target_its_tab_runs_goes_there_and_starts_nothing() {
    let (mut k, ply) = enter_shop(&ls_issei(&[("run - demo-shop", 9, "issei")]), None);
    assert_eq!(
        status_with(&mut k, "running already"),
        "run - demo-shop: running already; went to its tab (Ply demo · tab 2) · Ctrl+k stops it"
    );
    assert!(ply_runs_of(&ply).is_empty(), "nothing started");
    assert!(
        ply.calls()
            .contains(&crate::ply::focus_args("issei", 9, "run - demo-shop")),
        "{:?}",
        ply.calls()
    );
    let row = shop(&mut k);
    assert!(
        tag_of(&row).starts_with("local · run: running "),
        "{}",
        tag_of(&row)
    );
    assert!(k.keys(&row).contains(&"Ctrl+k stop".to_string()));
}

/// The env a Run row was last launched in is the one on it next time
/// (config `run_envs`); Enter needs no env step.
#[test]
fn the_env_a_row_was_last_run_in_is_on_it_next_time() {
    let (mut k, _f, ply) = with_ply("issei 1.5.0\n", "ply 3.23.0\n", PLY_LS);
    set_env(&mut k, "demo-shop", "qa");
    let row = shop(&mut k);
    let Action::Issei(Op::Launch {
        row: r,
        test: false,
    }) = k.activate(&row)
    else {
        panic!("Enter launches the row")
    };
    assert_eq!(k.launch_row(r, false, &waker()), RowLaunch::InPly);
    status_with(&mut k, "running in Ply");
    let run = ply_runs_of(&ply).remove(0);
    assert!(run.windows(2).any(|w| w == ["--env", "qa"]), "{run:?}");
    assert_eq!(
        k.envs.get("issei:demo-shop").map(String::as_str),
        Some("qa")
    );
    let (mut again, _) = fake();
    again.set_envs(&k.envs);
    assert_eq!(tag_of(&shop(&mut again)), "qa", "pre-selected");
}

const LIST_SYNC: &str = include_str!("../testdata/issei-6.1-spec-list-sync.json");

/// Issei 6.1.0's `LIST_SYNC` (a real `list --json`, paths moved under
/// `root`, whose app folders are made) with Ply 3.23.0.
fn sync_source(
    root: &std::path::Path,
) -> (IsseiSource, Arc<Fake>, Arc<crate::ply::tests::FakePly>) {
    let list = LIST_SYNC.replace("/Users/me/src", &root.to_string_lossy());
    for d in ["mixed-mono/backend", "mixed-mono/frontend", "py-uv-fastapi"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    let (k, f, p) = with_ply("issei 1.5.0\n", "ply 3.23.0\n", "[]");
    *f.list.lock().unwrap() = Some(Box::leak(list.into_boxed_str()));
    (k, f, p)
}

/// The user's "we can give options likes dependency updates. most node,
/// rust, go or python have a file that can do syncs": Run's `Sync
/// dependencies` lists the apps Issei reports a command for (an app with
/// none has no row), the exact command in the hint and the detail; Enter
/// runs it in session `issei`, tab `sync - <slug>/<app>`, its pane kept.
/// Issei runs nothing; Enter again while it runs goes to it.
#[test]
fn sync_dependencies_rows_run_issei_s_command_in_their_tab() {
    let tmp = scratch_events("sync");
    std::fs::create_dir_all(&tmp).unwrap();
    let root = tmp.canonicalize().unwrap();
    let (mut k, f, ply) = sync_source(&root);
    let rows = level(&mut k, &[2]);
    let group = row_named(&rows, "Sync dependencies").clone();
    let Row::Node { child: Some(c), .. } = group else {
        panic!("a group")
    };
    let kids = level(&mut k, &[2, c]);
    assert_eq!(
        texts(&kids),
        [
            "mixed-mono/backend",
            "mixed-mono/frontend",
            "py-uv-fastapi/svc"
        ],
        "locust has no file to sync from: no row"
    );
    assert_eq!(hint_of(&kids[0]), "uv sync · from backend/pyproject.toml");
    assert_eq!(
        hint_of(&kids[1]),
        "npm install · from frontend/package.json"
    );
    let id = id_of(&kids[0]);
    assert_eq!(
        k.keys(&kids[0]),
        ["Enter sync dependencies", "Ctrl+o the command"]
    );
    let Some(Op::Show(d)) = k.ctrl_o(id) else {
        panic!("Ctrl+o: the command")
    };
    let text = detail_text(&mut k, d);
    for want in [
        "command     uv sync",
        "from        backend/pyproject.toml",
        "tab         sync - mixed-mono/backend (the Ply window you were in, else session issei)",
        "runs nothing and writes nothing",
    ] {
        assert!(text.contains(want), "{want}: {text}");
    }
    let Action::Issei(Op::Sync(n)) = k.activate(&kids[0]) else {
        panic!("Enter syncs")
    };
    assert_eq!(k.sync(n, &waker()), RowLaunch::InPly);
    status_with(&mut k, "running in Ply");
    let runs = ply_runs_of(&ply);
    assert_eq!(runs.len(), 1, "{runs:?}");
    let run: Vec<String> = runs[0]
        .iter()
        .filter(|a| *a != "--no-window")
        .cloned()
        .collect();
    let backend = root
        .join("mixed-mono/backend")
        .to_string_lossy()
        .into_owned();
    assert_eq!(
        run[..8],
        [
            "run",
            "issei",
            "--new",
            "--tab",
            "--cwd",
            backend.as_str(),
            "--title",
            "sync - mixed-mono/backend"
        ]
    );
    assert!(run.contains(&"--keep".to_string()));
    assert_eq!(run[run.len() - 2..], ["uv", "sync"]);
    assert!(
        !calls(&f).iter().any(|c| c.iter().any(|a| a == "sync")),
        "Issei runs nothing: {:?}",
        calls(&f)
    );
    // While it runs: its row says so; Enter goes to it, nothing again.
    let kids = level(&mut k, &[2, c]);
    assert!(
        tag_of(&kids[0]).starts_with("running "),
        "{}",
        tag_of(&kids[0])
    );
    assert_eq!(k.keys(&kids[0])[..2], ["Enter go to it", "Ctrl+k stop"]);
    assert_eq!(k.sync(n, &waker()), RowLaunch::InPly);
    status_with(&mut k, "went to its tab");
    assert_eq!(ply_runs_of(&ply).len(), 1, "one copy");
    let _ = std::fs::remove_dir_all(&tmp);
}

// ───────── 3.50.0: make targets (Issei 7.1.0's `make`) ─────────

/// `LIST_SYNC` with a root Makefile in py-uv-fastapi, as Issei 7.1.0
/// reports it (`make` per project); mixed-mono has none (`null`).
fn make_source(
    root: &std::path::Path,
) -> (IsseiSource, Arc<Fake>, Arc<crate::ply::tests::FakePly>) {
    let mut list: serde_json::Value =
        serde_json::from_str(&LIST_SYNC.replace("/Users/me/src", &root.to_string_lossy())).unwrap();
    let proj = root.join("py-uv-fastapi").to_string_lossy().into_owned();
    for p in list.as_array_mut().unwrap() {
        p["make"] = if p["slug"] == "py-uv-fastapi" {
            serde_json::json!({
                "file": format!("{proj}/Makefile"),
                "cwd": proj,
                "targets": [
                    {"name": "install", "desc": "Install the dependencies", "phony": true},
                    {"name": "test", "desc": "Run the tests", "phony": true},
                    {"name": "run", "desc": null, "phony": false},
                    // Never from Issei 7.1.0 (it refuses such names); a
                    // second check here keeps it out of argv all the same.
                    {"name": "bad;rm", "desc": null, "phony": false},
                    {"name": "-n", "desc": null, "phony": false}
                ]
            })
        } else {
            serde_json::Value::Null
        };
    }
    for d in ["mixed-mono/backend", "mixed-mono/frontend", "py-uv-fastapi"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    let (k, f, p) = with_ply("issei 1.5.0\n", "ply 3.23.0\n", "[]");
    *f.list.lock().unwrap() = Some(Box::leak(list.to_string().into_boxed_str()));
    (k, f, p)
}

/// A fake `make` (3.52.0): each in-panel run's args, environment and
/// dir recorded; a line on stdout and one on stderr; then it holds until
/// stopped (`hold`), or exits `code`.
/// One in-panel make: its args, environment and dir.
type MakeCall = (Vec<String>, Vec<(String, String)>, PathBuf);

struct FakeMake {
    calls: Mutex<Vec<MakeCall>>,
    hold: bool,
    code: i32,
}

impl FakeMake {
    fn new(hold: bool, code: i32) -> Arc<FakeMake> {
        Arc::new(FakeMake {
            calls: Mutex::new(Vec::new()),
            hold,
            code,
        })
    }

    fn calls(&self) -> Vec<MakeCall> {
        self.calls.lock().unwrap().clone()
    }
}

impl Runner for FakeMake {
    fn run(
        &self,
        args: &[String],
        _: Duration,
        _: Option<&std::sync::atomic::AtomicBool>,
    ) -> (Option<i32>, Result<Output, Failure>) {
        panic!("make runs as a group, never so: {args:?}")
    }

    fn stream_group(
        &self,
        args: &[String],
        env: &[(String, String)],
        cwd: &Path,
        stop: &std::sync::atomic::AtomicBool,
        on_pid: &mut dyn FnMut(u32),
        sink: &mut dyn FnMut(Pipe, &[u8]),
    ) -> (Option<i32>, Result<(), Failure>) {
        self.calls
            .lock()
            .unwrap()
            .push((args.to_vec(), env.to_vec(), cwd.to_path_buf()));
        // No real pid: 0 is never put in the live table.
        on_pid(0);
        sink(Pipe::Out, b"uv run pytest -q\n3 passed in 0.1s\n");
        sink(Pipe::Err, b"make: *** [test] Error 2\n");
        if self.hold {
            let t = Instant::now();
            while !stop.load(Ordering::Relaxed) && t.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(5));
            }
            // As a process group SIGTERMed: no exit code.
            return (None, Ok(()));
        }
        if self.code == 0 {
            (Some(0), Ok(()))
        } else {
            (Some(self.code), Err(Failure::Exit(String::new())))
        }
    }
}

/// The user's "many use make files with commands; those make files
/// should be in the root. maybe the move is to show make commands there
/// and launch them through pluck and use output in a window there": a
/// project with a root Makefile lists `make <target>` rows under it in
/// All projects (the `## text` as the hint). 3.52.0, the user's "on pluck
/// when i run make commands seem like they spin up a new terminal
/// session. they should be done on plucks own ui": Enter runs `make
/// <target>` (one argument, no shell) here in the panel, in the project's
/// root, stdin closed, its output in its run view; no Ply needed, none
/// asked. Enter again while it runs shows that view, nothing started
/// twice; Ctrl+k stops it; the output stays once it ends (Ctrl+o). Its
/// Sync dependencies rows are gone (the Makefile says how it installs);
/// another project keeps them.
#[test]
fn make_targets_are_rows_under_their_project_and_run_in_the_panel() {
    let tmp = scratch_events("make");
    std::fs::create_dir_all(&tmp).unwrap();
    let root = tmp.canonicalize().unwrap();
    let (mut k, f, ply) = make_source(&root);
    let make = FakeMake::new(true, 0);
    k.make = make.clone();
    // Run: py-uv-fastapi has a Makefile, so no sync row of its.
    let rows = level(&mut k, &[2]);
    let Row::Node { child: Some(c), .. } = row_named(&rows, "Sync dependencies").clone() else {
        panic!("a group")
    };
    assert_eq!(
        texts(&level(&mut k, &[2, c])),
        ["mixed-mono/backend", "mixed-mono/frontend"],
        "py-uv-fastapi/svc: its Makefile says how it installs"
    );
    // All projects › py-uv-fastapi: its app, then its targets.
    let projects = level(&mut k, &[0]);
    let Row::Node { child: Some(p), .. } = row_named(&projects, "py-uv-fastapi").clone() else {
        panic!("a project group")
    };
    let kids = level(&mut k, &[0, p]);
    assert_eq!(
        texts(&kids),
        ["svc", "make install", "make test", "make run"],
        "unsafe names are no rows"
    );
    assert_eq!(hint_of(&kids[2]), "Run the tests");
    assert_eq!(hint_of(&kids[3]), "from Makefile");
    // mixed-mono has no Makefile: no make rows.
    let Row::Node { child: Some(m), .. } = row_named(&projects, "mixed-mono").clone() else {
        panic!("a project group")
    };
    assert!(
        !texts(&level(&mut k, &[0, m]))
            .iter()
            .any(|t| t.starts_with("make ")),
    );
    let test = kids[2].clone();
    assert_eq!(
        k.keys(&test),
        [
            "Enter make test here",
            "Shift+Enter in a Ply tab",
            "Ctrl+o the command"
        ]
    );
    let Some(Op::Show(d)) = k.ctrl_o(id_of(&test)) else {
        panic!("Ctrl+o: the command")
    };
    let text = detail_text(&mut k, d);
    for want in [
        "Run the tests",
        "command     make test",
        "phony       yes",
        "tab         make - py-uv-fastapi: test (the Ply window you were in, else session issei)",
        "Enter runs it here in the panel",
        "Its stdin is closed and it has no terminal",
        "Shift+Enter runs it in that Ply tab instead",
        "nothing is written in the project",
    ] {
        assert!(text.contains(want), "{want}: {text}");
    }
    let Action::Issei(Op::Make(n)) = k.activate(&test) else {
        panic!("Enter runs make")
    };
    let id = RUN_ID | n as u64;
    assert_eq!(k.make(n, &waker()), RowLaunch::Show(id));
    let t = Instant::now();
    while make.calls().is_empty() {
        assert!(t.elapsed() < Duration::from_secs(2), "make never ran");
        std::thread::sleep(Duration::from_millis(5));
    }
    let proj = root.join("py-uv-fastapi");
    let (args, env, cwd) = make.calls()[0].clone();
    assert_eq!(args, ["test"], "the target, one argument, no shell");
    assert_eq!(env, [("PATH".to_string(), k.launch_path())]);
    assert_eq!(cwd, proj, "the Makefile's dir");
    assert!(
        ply.calls().iter().all(|c| c[0] == "--version"),
        "no Ply run, ls or focus: {:?}",
        ply.calls()
    );
    assert!(
        !calls(&f).iter().any(|c| c.iter().any(|a| a == "make")),
        "Issei runs nothing: {:?}",
        calls(&f)
    );
    // Its run view: what it runs and where, stdin closed, its output.
    assert!(k.running(id));
    let t = Instant::now();
    while !view_text(&k, id).contains("3 passed") {
        assert!(
            t.elapsed() < Duration::from_secs(2),
            "{}",
            view_text(&k, id)
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let v = view_text(&k, id);
    assert!(
        v.starts_with(&format!(
            "make test in {} · stdin closed (no terminal)",
            proj.display()
        )),
        "{v}"
    );
    assert_eq!(
        k.detail(id).map(|d| d.title),
        Some("make - py-uv-fastapi: test".to_string())
    );
    // While it runs: Enter shows it again, nothing twice; Shift+Enter
    // does not start it in Ply as well.
    let kids = level(&mut k, &[0, p]);
    assert_eq!(
        k.keys(&kids[2]),
        ["Enter its output", "Ctrl+k stop", "Ctrl+o the command"]
    );
    assert_eq!(k.make(n, &waker()), RowLaunch::Show(id));
    assert_eq!(
        k.make_tab_op(id_of(&kids[2])),
        Some(Op::MakeInPly(n)),
        "Shift+Enter on a make row"
    );
    assert_eq!(k.make_in_ply(n, &waker()), RowLaunch::Show(id));
    status_with(&mut k, "running here in the panel already");
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(make.calls().len(), 1, "one run");
    assert!(ply_runs_of(&ply).is_empty(), "{:?}", ply.calls());
    // Ctrl+k on its row: the SIGTERM (here: the stop flag).
    assert_eq!(
        k.stop(id_of(&kids[2]), &waker()).as_deref(),
        Some("stopping… (SIGTERM sent)")
    );
    let t = Instant::now();
    while k.running(id) {
        k.receive();
        assert!(t.elapsed() < Duration::from_secs(2), "still running");
        std::thread::sleep(Duration::from_millis(5));
    }
    status_with(&mut k, "make - py-uv-fastapi: test: stopped · ");
    let v = view_text(&k, id);
    assert!(v.contains("3 passed"), "the output stays: {v}");
    let Some(Body::Rich {
        run: Some(RunState::Done(end)),
        ..
    }) = k.detail(id).map(|d| d.body)
    else {
        panic!("ended")
    };
    assert!(end.starts_with("stopped · "), "{end}");
    let kids = level(&mut k, &[0, p]);
    assert_eq!(
        k.keys(&kids[2]),
        [
            "Enter make test here",
            "Shift+Enter in a Ply tab",
            "Ctrl+o last run"
        ]
    );
    assert_eq!(k.ctrl_o(id_of(&kids[2])), Some(Op::LastRun(n)));
    // A target that fails: its exit and last stderr line in the footer,
    // and in its view where it can have a terminal.
    let failing = FakeMake::new(false, 2);
    k.make = failing.clone();
    assert_eq!(k.make(n, &waker()), RowLaunch::Show(id));
    status_with(&mut k, "make - py-uv-fastapi: test: exit 2");
    let v = view_text(&k, id);
    assert!(
        v.contains("Shift+Enter on its row runs it in a Ply tab"),
        "{v}"
    );
    assert_eq!(failing.calls().len(), 1);
    assert!(
        ply.calls().iter().all(|c| c[0] == "--version"),
        "never Ply: {:?}",
        ply.calls()
    );
    let _ = std::fs::remove_dir_all(&tmp);
}

/// 3.52.0: Shift+Enter on a make row is 3.50.0's Enter: `make <target>`
/// in its Ply tab (a terminal, for a target that asks for input), in the
/// project's root, session `issei`, tab `make - <slug>: <target>`, its
/// pane kept for the output, never a split; Enter (or Shift+Enter) while
/// it runs there goes to it.
#[test]
fn shift_enter_runs_a_make_target_in_its_ply_tab() {
    let tmp = scratch_events("make-ply");
    std::fs::create_dir_all(&tmp).unwrap();
    let root = tmp.canonicalize().unwrap();
    let (mut k, f, ply) = make_source(&root);
    let make = FakeMake::new(true, 0);
    k.make = make.clone();
    let projects = level(&mut k, &[0]);
    let Row::Node { child: Some(p), .. } = row_named(&projects, "py-uv-fastapi").clone() else {
        panic!("a project group")
    };
    let test = level(&mut k, &[0, p])[2].clone();
    let Some(Op::MakeInPly(n)) = k.make_tab_op(id_of(&test)) else {
        panic!("Shift+Enter: in a Ply tab")
    };
    let svc = level(&mut k, &[0, p])[0].clone();
    assert_eq!(k.make_tab_op(id_of(&svc)), None, "svc: not a make row");
    assert_eq!(k.make_in_ply(n, &waker()), RowLaunch::InPly);
    status_with(&mut k, "running in Ply");
    let runs = ply_runs_of(&ply);
    assert_eq!(runs.len(), 1, "{runs:?}");
    let run: Vec<String> = runs[0]
        .iter()
        .filter(|a| *a != "--no-window")
        .cloned()
        .collect();
    let proj = root.join("py-uv-fastapi").to_string_lossy().into_owned();
    assert_eq!(
        run[..10],
        [
            "run",
            "issei",
            "--new",
            "--tab",
            "--cwd",
            proj.as_str(),
            "--title",
            "make - py-uv-fastapi: test",
            "--tab-title",
            "make - py-uv-fastapi: test"
        ]
    );
    assert!(run.contains(&"--keep".to_string()), "the output stays");
    assert_eq!(run[run.len() - 2..], ["make", "test"]);
    never_split(&ply);
    assert!(make.calls().is_empty(), "nothing in the panel");
    assert!(
        !calls(&f).iter().any(|c| c.iter().any(|a| a == "make")),
        "Issei runs nothing: {:?}",
        calls(&f)
    );
    // While it runs there: its row says so; Enter goes to it, nothing
    // again, nothing in the panel either.
    let kids = level(&mut k, &[0, p]);
    assert!(
        tag_of(&kids[2]).starts_with("running "),
        "{}",
        tag_of(&kids[2])
    );
    assert_eq!(k.keys(&kids[2])[..2], ["Enter go to it", "Ctrl+k stop"]);
    assert_eq!(k.make(n, &waker()), RowLaunch::InPly);
    status_with(&mut k, "went to its tab");
    assert_eq!(k.make_in_ply(n, &waker()), RowLaunch::InPly);
    status_with(&mut k, "went to its tab");
    assert_eq!(ply_runs_of(&ply).len(), 1, "one copy");
    assert!(make.calls().is_empty(), "nothing in the panel");
    let _ = std::fs::remove_dir_all(&tmp);
}

/// 3.52.0: no Ply (or one too old to run): Enter still runs a make
/// target in the panel; Shift+Enter says what it needs and how to run it
/// in a terminal, and starts nothing.
#[test]
fn a_make_target_runs_in_the_panel_without_ply() {
    let tmp = scratch_events("make-no-ply");
    std::fs::create_dir_all(&tmp).unwrap();
    let root = tmp.canonicalize().unwrap();
    let (mut k, _f, _ply) = make_source(&root);
    k.ply = None;
    let make = FakeMake::new(false, 0);
    k.make = make.clone();
    let projects = level(&mut k, &[0]);
    let Row::Node { child: Some(p), .. } = row_named(&projects, "py-uv-fastapi").clone() else {
        panic!("a project group")
    };
    let test = level(&mut k, &[0, p])[2].clone();
    let Some(Op::MakeInPly(n)) = k.make_tab_op(id_of(&test)) else {
        panic!("Shift+Enter: in a Ply tab")
    };
    assert_eq!(k.make_in_ply(n, &waker()), RowLaunch::Wait);
    let said = status_with(&mut k, "a make target in a Ply tab");
    assert!(said.contains("Enter runs it here in the panel"), "{said}");
    assert!(said.contains("&& make test"), "{said}");
    assert!(make.calls().is_empty());
    assert_eq!(k.make(n, &waker()), RowLaunch::Show(RUN_ID | n as u64));
    status_with(&mut k, "make - py-uv-fastapi: test: done");
    assert_eq!(make.calls().len(), 1);
    let _ = std::fs::remove_dir_all(&tmp);
}

/// A make target's tab name, and the names Pluck refuses as argv.
#[test]
fn a_make_tab_is_named_for_its_project_and_target() {
    assert_eq!(make_title("shop", "test"), "make - shop: test");
    assert!(crate::ply::pluck_named(&make_title("shop", "docker-build")));
    for ok in ["test", "docker-build", "build/x.o", "a.b_c+d"] {
        assert!(parse::safe_target(ok), "{ok}");
    }
    for bad in [
        "", "-n", ".PHONY", "a b", "a;b", "$(X)", "a|b", "`x`", "a'b",
    ] {
        assert!(!parse::safe_target(bad), "{bad}");
    }
}

/// An Issei before 6.1.0 says no `sync`: no Sync dependencies group.
#[test]
fn no_sync_dependencies_group_without_issei_s_commands() {
    let (mut k, _f) = fake();
    let rows = level(&mut k, &[2]);
    assert!(
        !texts(&rows).contains(&"Sync dependencies".to_string()),
        "{:?}",
        texts(&rows)
    );
}

#[path = "native_tests.rs"]
mod native_tests;

// ── Unreleased: nothing held more than a day (`keep`, `sources::sweep`) ──

/// Each open past `FRESH` lists Env's levels again, a node per row; the
/// open's compaction keeps the arena at what the tree reaches plus
/// `COMPACT_SLACK` (it grew by every listing before, ~3,000 nodes here).
#[test]
fn reloads_leave_the_issei_arena_at_a_fixed_size() {
    use crate::sources::sweep::{COMPACT_SLACK, InUse};
    let (mut k, _f) = fake();
    let first = {
        env_keys(&mut k, 0);
        k.nodes.len()
    };
    for i in 0..150 {
        // An open a minute on (`on_open`'s `reset` past `FRESH`), the
        // panel's compaction, then Env's keys listed again.
        k.reset(Duration::ZERO);
        Source::compact(&mut k, &InUse::default());
        let p = env_keys(&mut k, 0);
        assert_eq!(
            texts(&k.rows_at(&p, 0, "")),
            ["PORT", "GREETING", "API_TOKEN", "ORIGINAL_ENV"]
        );
        assert!(
            k.nodes.len() <= first + COMPACT_SLACK,
            "open {i}: {} nodes alive (first {first})",
            k.nodes.len()
        );
    }
    assert!(
        k.nodes.made() > first + 2 * COMPACT_SLACK,
        "listed each time"
    );
    assert_eq!(k.nodes.misses(), 0, "no freed node was read");
}

/// A sweep a day on keeps the level and rows the panel shows and its
/// open detail; with nothing held it drops every level, detail and
/// finished run, and the levels list again when shown.
#[test]
fn an_issei_sweep_keeps_what_is_held_and_releases_the_rest() {
    use crate::sources::sweep::{InUse, UNUSED};
    let (mut k, _f) = fake();
    let apps = level(&mut k, &[0, 0]);
    let Action::Detail(id) = k.activate(&apps[0]) else {
        panic!("Enter shows the app")
    };
    let shown = detail_text(&mut k, id);
    // Listed again behind the panel: the rows shown are the old ones.
    Source::reload(&mut k, &[0]);
    level(&mut k, &[0, 0]);
    let mut held = InUse {
        paths: vec![vec![0, 0]],
        ..InUse::default()
    };
    held.ids.extend(apps.iter().map(id_of));
    held.ids.insert(id);
    k.open_detail(id, &waker());
    detail_text(&mut k, id);
    let later = Instant::now() + UNUSED + Duration::from_secs(60);
    let before = k.nodes.len();
    Source::sweep(&mut k, later, &held);
    assert!(k.nodes.len() < before, "{} of {before}", k.nodes.len());
    assert_eq!(
        k.node_of(id).map(|n| n.text.clone()),
        Some(texts(&apps)[0].clone())
    );
    // An app's detail is built from its node and the listing.
    assert_eq!(detail_text(&mut k, id), shown, "the open detail stays");
    Source::sweep(&mut k, later, &InUse::default());
    assert!(k.details.is_empty());
    assert!(loading(&k, &[0]) || k.rows_at(&[0], 0, "").is_empty());
    assert_eq!(k.nodes.misses(), 0);
    assert_eq!(texts(&level(&mut k, &[0, 0])), texts(&apps));
}

/// A project's values go once the panel has been hidden `VALUES_HOLD`
/// (`forget_values`); Env lists them again when shown.
#[test]
fn issei_values_are_forgotten_and_listed_again() {
    let (mut k, _f) = fake();
    let p = env_keys(&mut k, 0);
    assert!(k.env.has("demo-shop"));
    Source::forget_values(&mut k);
    assert!(!k.env.has("demo-shop"));
    let p2 = env_keys(&mut k, 0);
    assert_eq!(p, p2);
    assert_eq!(
        k.rows_at(&p, 0, "").iter().map(hint_of).collect::<Vec<_>>(),
        ["4517", "hello", "••••••••", "keep-me"]
    );
}
