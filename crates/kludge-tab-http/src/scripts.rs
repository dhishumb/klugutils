//! Pre / post scripts and tests, run as external `node` / `python3`
//! processes with a Bruno shim in front of them.
//!
//! A send collects its scripts as [`Segment`]s in Bruno's order: the
//! collection's pre-request, each folder's (outer to inner), the
//! request's; then after the response the request's post-response, each
//! folder's (inner to outer), the collection's, then the `tests` blocks in
//! the same order. Contiguous segments of one language run in **one**
//! process: the shim (`assets/bru.js`, `assets/bru.py`, passed with
//! `-e` / `-c`) reads `{"ctx", "segments"}` from stdin and runs each
//! segment as a function with `bru`, `req`, `res`, `test` and `expect`
//! in scope, so a var one level sets is there for the next.
//!
//! What the scripts change comes back on stdout as one line,
//! `__KLUDGE_SHIM__ {json}` ([`ScriptMutations`]); a script that prints
//! the JSON itself (the pre-shim protocol: `{"set_vars": {...}}` on its
//! last line, reading `KLUDGE_CTX`) still works, the shim's line merged
//! over it. `KLUDGE_CTX` stays set while the context is under 120 KB (an
//! environment variable that big fails the spawn on Linux).

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::{ScriptLang, ScriptOutput, WorkingState};

/// The node shim (`node -e`).
pub(crate) const JS_SHIM: &str = include_str!("../assets/bru.js");
/// The python shim (`python3 -c`).
pub(crate) const PY_SHIM: &str = include_str!("../assets/bru.py");
/// The prefix of the shim's result line.
pub(crate) const MARKER: &str = "__KLUDGE_SHIM__ ";
/// `KLUDGE_CTX` is set only below this many bytes.
const CTX_ENV_LIMIT: usize = 120_000;

/// One script to run: where it comes from (`collection pre-request`,
/// `folder users tests`, ...), its language and its code.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Segment {
    pub label: String,
    pub lang: ScriptLang,
    pub code: String,
}

impl Segment {
    /// A segment, or `None` for a blank script.
    pub(crate) fn new(label: impl Into<String>, lang: ScriptLang, code: &str) -> Option<Segment> {
        (!code.trim().is_empty()).then(|| Segment {
            label: label.into(),
            lang,
            code: code.to_string(),
        })
    }
}

/// Contiguous runs of one language: one process each.
pub(crate) fn groups(segs: &[Segment]) -> Vec<(ScriptLang, Vec<&Segment>)> {
    let mut out: Vec<(ScriptLang, Vec<&Segment>)> = Vec::new();
    for s in segs {
        match out.last_mut() {
            Some((l, v)) if *l == s.lang => v.push(s),
            _ => out.push((s.lang, vec![s])),
        }
    }
    out
}

/// One `test(name, fn)` result.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub(crate) struct ShimTest {
    pub name: String,
    pub pass: bool,
    #[serde(default)]
    pub message: String,
}

/// What a script asked for.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct ScriptMutations {
    #[serde(default)]
    pub set_vars: BTreeMap<String, String>,
    #[serde(default)]
    pub set_headers: BTreeMap<String, String>,
    #[serde(default)]
    pub remove_headers: Vec<String>,
    #[serde(default)]
    pub set_url: Option<String>,
    #[serde(default)]
    pub set_method: Option<String>,
    #[serde(default)]
    pub set_body: Option<String>,
    #[serde(default)]
    pub set_timeout_ms: Option<u64>,
    #[serde(default)]
    pub tests: Vec<ShimTest>,
    /// `bru.setNextRequest(name)` (the runner jumps there).
    #[serde(default)]
    pub next_request: Option<String>,
    /// `bru.setNextRequest(null)` / `bru.runner.stopExecution()`.
    #[serde(default)]
    pub stop_run: bool,
    /// `bru.runner.skipRequest()` in a pre-request script.
    #[serde(default)]
    pub skip_request: bool,
}

impl ScriptMutations {
    /// `other` over `self` (later wins).
    fn merge(&mut self, other: ScriptMutations) {
        self.set_vars.extend(other.set_vars);
        for k in &other.remove_headers {
            self.set_headers.remove(k);
        }
        self.set_headers.extend(other.set_headers);
        self.remove_headers.extend(other.remove_headers);
        self.set_url = other.set_url.or(self.set_url.take());
        self.set_method = other.set_method.or(self.set_method.take());
        self.set_body = other.set_body.or(self.set_body.take());
        self.set_timeout_ms = other.set_timeout_ms.or(self.set_timeout_ms);
        self.tests.extend(other.tests);
        self.next_request = other.next_request.or(self.next_request.take());
        self.stop_run |= other.stop_run;
        self.skip_request |= other.skip_request;
    }
}

/// What the runner does after a step.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Flow {
    /// The next request in order.
    #[default]
    Next,
    /// `bru.setNextRequest(name)`.
    Goto(String),
    /// `bru.setNextRequest(null)` / `bru.runner.stopExecution()`.
    Stop,
}

impl Flow {
    /// The flow after a script's mutations.
    pub(crate) fn after(self, m: &ScriptMutations) -> Flow {
        if m.stop_run {
            Flow::Stop
        } else if let Some(n) = &m.next_request {
            Flow::Goto(n.clone())
        } else {
            self
        }
    }
}

/// `stdout` without the shim's line, and the mutations: the legacy JSON
/// (the whole output, or its last line) with the shim's merged over it.
pub(crate) fn parse_output(stdout: &str) -> (String, Option<ScriptMutations>) {
    let mut shown: Vec<&str> = Vec::new();
    let mut shim: Option<ScriptMutations> = None;
    for line in stdout.lines() {
        match line.strip_prefix(MARKER) {
            Some(json) => {
                if let Ok(m) = serde_json::from_str::<ScriptMutations>(json) {
                    shim = Some(m);
                }
            }
            None => shown.push(line),
        }
    }
    while shown.last().is_some_and(|l| l.trim().is_empty()) {
        shown.pop();
    }
    let text = shown.join("\n");
    let legacy = serde_json::from_str::<ScriptMutations>(text.trim())
        .ok()
        .or_else(|| {
            let last = text.lines().map(str::trim).rfind(|l| !l.is_empty())?;
            serde_json::from_str::<ScriptMutations>(last).ok()
        });
    let out = match (legacy, shim) {
        (Some(mut l), Some(s)) => {
            l.merge(s);
            Some(l)
        }
        (l, s) => l.or(s),
    };
    (text, out)
}

/// The response, for a post-response script's context.
pub(crate) struct ResCtx<'a> {
    pub status: u16,
    pub status_text: &'a str,
    pub headers: &'a [(String, String)],
    pub body: &'a str,
    pub time_ms: u128,
}

/// Everything a script sees (`ctx` in the shim; `KLUDGE_CTX`).
pub(crate) struct CtxIn<'a> {
    pub phase: &'a str,
    pub name: &'a str,
    pub env_name: &'a str,
    pub env_vars: &'a BTreeMap<String, String>,
    pub state: &'a WorkingState,
    pub timeout_ms: u64,
    pub cwd: &'a str,
    pub res: Option<ResCtx<'a>>,
}

/// The context as JSON.
pub(crate) fn context(c: &CtxIn) -> serde_json::Value {
    let mut v = serde_json::json!({
        "phase": c.phase,
        "cwd": c.cwd,
        "request": {
            "name": c.name,
            "method": c.state.method,
            "url": c.state.url,
            "headers": c.state.headers,
            "params": c.state.params,
            "body": c.state.body,
            "timeout_ms": c.timeout_ms,
        },
        "env": { "name": c.env_name, "vars": c.env_vars },
    });
    if let Some(r) = &c.res {
        v["response"] = serde_json::json!({
            "status": r.status,
            "status_text": r.status_text,
            "headers": r.headers.iter().map(|(k, v)| serde_json::json!([k, v])).collect::<Vec<_>>(),
            "body": r.body,
            "json": serde_json::from_str::<serde_json::Value>(r.body).ok(),
            "time_ms": r.time_ms as u64,
        });
    }
    v
}

/// The python shim as an importable module in the temp dir
/// (`kludge-shim/kludge_bru_<hash>.py`), so python caches its bytecode:
/// compiling the shim is ~3 ms of every run otherwise. `None` (the shim
/// is passed with `-c`) when it can't be written.
fn py_module() -> Option<(std::path::PathBuf, String)> {
    use std::sync::atomic::{AtomicBool, Ordering};
    static NAMES: std::sync::OnceLock<(std::path::PathBuf, String, std::path::PathBuf)> =
        std::sync::OnceLock::new();
    static CHECKED: AtomicBool = AtomicBool::new(false);
    let (dir, module, file) = NAMES.get_or_init(|| {
        use sha2::Digest;
        let hash = sha2::Sha256::digest(PY_SHIM.as_bytes());
        let hex: String = hash.iter().take(6).map(|b| format!("{b:02x}")).collect();
        let module = format!("kludge_bru_{hex}");
        let dir = std::env::temp_dir().join("kludge-shim");
        let file = dir.join(format!("{module}.py"));
        (dir, module, file)
    });
    // Every run: a temp cleaner may have taken it (a stat). The first run
    // in this process also checks the text, and that the directory is
    // owner-only (it goes first on python's import path).
    let fresh = if CHECKED.load(Ordering::Relaxed) {
        file.is_file()
    } else {
        private_dir(dir)?;
        std::fs::read_to_string(file).is_ok_and(|t| t == PY_SHIM)
    };
    if !fresh {
        private_dir(dir)?;
        // Written beside and renamed: a concurrent run never imports half
        // a file.
        let tmp = dir.join(format!("{module}.{}.tmp", std::process::id()));
        std::fs::write(&tmp, PY_SHIM).ok()?;
        std::fs::rename(&tmp, file).ok()?;
    }
    CHECKED.store(true, Ordering::Relaxed);
    Some((dir.clone(), module.clone()))
}

/// `dir` exists as a real directory only its owner can enter (made
/// `0700`; an older one tightened). `None` when it can't be - a
/// symlink, or a directory another user made on a shared `/tmp`: python
/// imports from it first, so a module planted there would run as us.
/// An owner-only directory of another user is unreadable to us, so the
/// shim's write fails and the caller falls back to `-c`.
fn private_dir(dir: &std::path::Path) -> Option<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        match std::fs::DirBuilder::new().mode(0o700).create(dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return None,
        }
        let meta = std::fs::symlink_metadata(dir).ok()?;
        if !meta.is_dir() {
            return None;
        }
        if meta.permissions().mode() & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).ok()?;
        }
        Some(())
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir).ok()
    }
}

/// A process's output.
#[derive(Default, Clone, Debug)]
pub(crate) struct RawScriptOutput {
    pub stdout: String,
    pub stderr: String,
    pub status: i32,
}

/// Run `segs` (one language) in one shim process.
pub(crate) async fn run_group(
    lang: ScriptLang,
    segs: &[&Segment],
    ctx: &serde_json::Value,
    child_env: &[(String, String)],
) -> RawScriptOutput {
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt;
    let py_import;
    let (program, flag, shim) = match lang {
        ScriptLang::Js => ("node", "-e", JS_SHIM),
        ScriptLang::Python => match py_module() {
            Some((dir, module)) => {
                py_import = format!(
                    "import sys; sys.path.insert(0, {}); import {module}",
                    serde_json::Value::String(dir.to_string_lossy().into_owned())
                );
                ("python3", "-c", py_import.as_str())
            }
            None => ("python3", "-c", PY_SHIM),
        },
    };
    let ctx_text = ctx.to_string();
    let payload = serde_json::json!({
        "ctx": ctx,
        "segments": segs.iter().map(|s| [s.label.as_str(), s.code.as_str()]).collect::<Vec<_>>(),
    })
    .to_string();
    let mut cmd = tokio::process::Command::new(program);
    // The session's profile env first; `KLUDGE_CTX` is ours.
    kludge_tab_api::apply_env(cmd.as_std_mut(), child_env);
    if ctx_text.len() < CTX_ENV_LIMIT {
        cmd.env("KLUDGE_CTX", &ctx_text);
    }
    let spawned = cmd
        .arg(flag)
        .arg(shim)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn();
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => {
            return RawScriptOutput {
                stdout: String::new(),
                stderr: format!("spawn '{program}' failed: {e}"),
                status: -1,
            };
        }
    };
    if let Some(mut stdin) = child.stdin.take() {
        // Written on its own task: a big payload must not wait on the
        // child draining its stdout first.
        tokio::spawn(async move {
            let _ = stdin.write_all(payload.as_bytes()).await;
            let _ = stdin.shutdown().await;
        });
    }
    match child.wait_with_output().await {
        Ok(out) => RawScriptOutput {
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            status: out.status.code().unwrap_or(-1),
        },
        Err(e) => RawScriptOutput {
            stdout: String::new(),
            stderr: format!("'{program}' failed: {e}"),
            status: -1,
        },
    }
}

impl ScriptOutput {
    /// Add one process's output to a phase's log.
    pub(crate) fn add(
        &mut self,
        lang: ScriptLang,
        raw: &RawScriptOutput,
        shown: &str,
        applied: bool,
    ) {
        let multi = self.ran;
        self.ran = true;
        self.lang = Some(lang);
        let sep = |s: &mut String| {
            if !s.is_empty() && !s.ends_with('\n') {
                s.push('\n');
            }
        };
        if multi {
            sep(&mut self.stdout);
            self.stdout.push_str(&format!("[{}]\n", lang.label()));
        }
        self.stdout.push_str(shown);
        if applied {
            sep(&mut self.stdout);
            self.stdout.push_str("[applied script mutations]\n");
        }
        sep(&mut self.stderr);
        self.stderr.push_str(&raw.stderr);
        if self.status == 0 {
            self.status = raw.status;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The python shim's directory goes first on the import path: it is
    /// made owner-only, an older looser one is tightened, and a symlink
    /// in its place is refused (the shim then runs with `-c`).
    #[cfg(unix)]
    #[test]
    fn the_shim_directory_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("kludge-shim-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;

        let made = base.join("made");
        assert!(private_dir(&made).is_some());
        assert_eq!(mode(&made), 0o700);

        let loose = base.join("loose");
        std::fs::create_dir(&loose).unwrap();
        std::fs::set_permissions(&loose, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(private_dir(&loose).is_some());
        assert_eq!(mode(&loose), 0o700);

        let link = base.join("link");
        std::os::unix::fs::symlink(&made, &link).unwrap();
        assert!(private_dir(&link).is_none());
        let _ = std::fs::remove_dir_all(&base);
    }
    use crate::{BodyKind, KvPair};

    fn has(program: &str) -> bool {
        std::process::Command::new(program)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    }

    fn state() -> WorkingState {
        WorkingState {
            method: "GET".into(),
            url: "{{base}}/users".into(),
            headers: vec![KvPair {
                key: "Accept".into(),
                value: "application/json".into(),
                enabled: true,
                secret: false,
            }],
            params: Vec::new(),
            body: String::new(),
            body_kind: BodyKind::None,
            body_content_type: String::new(),
            body_variables: String::new(),
            body_form: Vec::new(),
            body_multipart: Vec::new(),
            auth: crate::Auth::default(),
        }
    }

    fn run(
        lang: ScriptLang,
        code: &str,
        res: bool,
    ) -> (RawScriptOutput, String, Option<ScriptMutations>) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let vars: BTreeMap<String, String> = [("base".to_string(), "http://x".to_string())]
            .into_iter()
            .collect();
        let st = state();
        let headers = vec![("Content-Type".to_string(), "application/json".to_string())];
        let ctx = context(&CtxIn {
            phase: if res { "post" } else { "pre" },
            name: "list users",
            env_name: "dev",
            env_vars: &vars,
            state: &st,
            timeout_ms: 30_000,
            cwd: "/tmp",
            res: res.then(|| ResCtx {
                status: 200,
                status_text: "OK",
                headers: &headers,
                body: r#"{"token":"t-123","items":[1,2]}"#,
                time_ms: 42,
            }),
        });
        let seg = Segment::new("request script", lang, code).unwrap();
        let raw = rt.block_on(run_group(lang, &[&seg], &ctx, &[]));
        let (shown, m) = parse_output(&raw.stdout);
        (raw, shown, m)
    }

    /// Plan test 1 (node): `bru.setVar`, `req.setHeader`,
    /// `res.getBody().token`, a passing and a failing `test`.
    #[test]
    fn the_node_shim_runs_a_bruno_script() {
        if !has("node") {
            eprintln!("skipped: `node` is not on PATH (the JS shim test needs it)");
            return;
        }
        let code = r#"
            bru.setVar("token", res.getBody().token);
            req.setHeader("X-Trace", "abc");
            console.log("hello from " + req.getName());
            test("status is 200", () => expect(res.getStatus()).to.equal(200));
            test("token shape", () => expect(res.getBody().token).to.be.a("string").and.match(/^t-/));
            test("not 500", () => expect(res.status).to.not.equal(500));
            test("has items", () => expect(res.body).to.have.property("items").that.has.lengthOf(2));
            test("one of", () => expect(res.getHeader("content-type")).to.be.oneOf(["application/json"]));
            test("fails", () => expect(res.getStatus()).to.equal(201));
            test("eql", () => expect({a: [1]}).to.eql({a: [1]}));
            test("include", () => expect("abcdef").to.include("cd"));
            test("numbers", () => { expect(5).to.be.above(4); expect(5).to.be.below(6); });
            test("flags", () => { expect(true).to.be.true; expect(false).to.be.false; expect(null).to.be.null; expect(undefined).to.be.undefined; });
            test("async", async () => { await bru.sleep(1); expect(bru.getVar("token")).to.equal("t-123"); });
        "#;
        let (raw, shown, m) = run(ScriptLang::Js, code, true);
        let m = m.unwrap_or_else(|| panic!("no mutations: {raw:?}"));
        assert_eq!(m.set_vars.get("token").map(String::as_str), Some("t-123"));
        assert_eq!(
            m.set_headers.get("X-Trace").map(String::as_str),
            Some("abc")
        );
        assert!(shown.contains("hello from list users"), "{shown}");
        assert!(!shown.contains(MARKER), "{shown}");
        let failed: Vec<&ShimTest> = m.tests.iter().filter(|t| !t.pass).collect();
        assert_eq!(m.tests.len(), 11, "{:#?}", m.tests);
        assert_eq!(failed.len(), 1, "{:#?}", m.tests);
        assert_eq!(failed[0].name, "fails");
        assert_eq!(failed[0].message, "expected 200 to equal 201");
    }

    /// An unknown Bruno call names itself; `res` in a pre script says why.
    #[test]
    fn the_node_shim_names_what_it_does_not_cover() {
        if !has("node") {
            eprintln!("skipped: `node` is not on PATH (the JS shim test needs it)");
            return;
        }
        let (raw, _, _) = run(ScriptLang::Js, "bru.runRequest('x');", true);
        assert!(
            raw.stderr
                .contains("bru.runRequest is not supported by kludge's Bruno shim"),
            "{raw:?}"
        );
        assert_eq!(raw.status, 1);
        let (raw, _, _) = run(ScriptLang::Js, "res.getStatus();", false);
        assert!(
            raw.stderr.contains("no response in a pre-request script"),
            "{raw:?}"
        );
        // Pre-request: url / method / body / next request.
        let (_, _, m) = run(
            ScriptLang::Js,
            "req.setUrl(req.getUrl() + '/1'); req.setMethod('post'); req.setBody({a: 1}); \
             bru.setNextRequest('other'); req.setTimeout(500); \
             bru.setVar('seen', bru.getVar('base') + '|' + bru.getEnvName() + '|' + bru.interpolate('{{base}}/x'));",
            false,
        );
        let m = m.unwrap();
        assert_eq!(m.set_url.as_deref(), Some("{{base}}/users/1"));
        assert_eq!(m.set_method.as_deref(), Some("POST"));
        assert_eq!(m.set_body.as_deref(), Some(r#"{"a":1}"#));
        assert_eq!(m.next_request.as_deref(), Some("other"));
        assert_eq!(m.set_timeout_ms, Some(500));
        assert_eq!(m.set_vars["seen"], "http://x|dev|http://x/x");
    }

    /// Plan test 1 (python): the same names, camelCase and snake_case.
    #[test]
    fn the_python_shim_runs_a_bruno_script() {
        if !has("python3") {
            eprintln!("skipped: `python3` is not on PATH (the Python shim test needs it)");
            return;
        }
        let code = r#"
bru.setVar("token", res.getBody()["token"])
bru.set_var("snake", "yes")
req.set_header("X-Trace", "abc")
print("hello from " + req.get_name())
test("status is 200", lambda: expect(res.get_status()).to.equal(200))
test("not 500", lambda: expect(res.status).to.not_.equal(500))
test("has items", lambda: expect(res.body).to.have.property("items"))
test("fails", lambda: expect(res.getStatus()).to.equal(201))

@test("decorated")
def _():
    expect(bru.get_var("token")).to.be.a("string")
"#;
        let (raw, shown, m) = run(ScriptLang::Python, code, true);
        let m = m.unwrap_or_else(|| panic!("no mutations: {raw:?}"));
        assert_eq!(m.set_vars.get("token").map(String::as_str), Some("t-123"));
        assert_eq!(m.set_vars.get("snake").map(String::as_str), Some("yes"));
        assert_eq!(
            m.set_headers.get("X-Trace").map(String::as_str),
            Some("abc")
        );
        assert!(shown.contains("hello from list users"), "{shown}");
        assert_eq!(m.tests.len(), 5, "{:#?}", m.tests);
        let failed: Vec<&ShimTest> = m.tests.iter().filter(|t| !t.pass).collect();
        assert_eq!(failed.len(), 1, "{:#?}", m.tests);
        assert_eq!(failed[0].message, "expected 200 to equal 201");
        let (raw, _, _) = run(ScriptLang::Python, "bru.runRequest('x')", true);
        assert!(
            raw.stderr
                .contains("bru.runRequest is not supported by kludge's Bruno shim"),
            "{raw:?}"
        );
    }

    /// A pre-shim script printing its own JSON still works.
    #[test]
    fn the_legacy_json_line_still_applies() {
        let (shown, m) = parse_output("log line\n{\"set_vars\":{\"a\":\"1\"}}\n");
        assert_eq!(m.unwrap().set_vars["a"], "1");
        assert!(shown.starts_with("log line"));
        let (_, m) = parse_output(
            "{\"set_vars\":{\"a\":\"1\",\"b\":\"1\"}}\n__KLUDGE_SHIM__ {\"set_vars\":{\"b\":\"2\"},\"tests\":[{\"name\":\"t\",\"pass\":true}]}\n",
        );
        let m = m.unwrap();
        assert_eq!(m.set_vars["a"], "1");
        assert_eq!(m.set_vars["b"], "2");
        assert_eq!(m.tests.len(), 1);
    }

    #[test]
    fn segments_group_by_language() {
        let s = |l| Segment::new("x", l, "1").unwrap();
        let segs = vec![
            s(ScriptLang::Js),
            s(ScriptLang::Js),
            s(ScriptLang::Python),
            s(ScriptLang::Js),
        ];
        let g = groups(&segs);
        assert_eq!(
            g.iter().map(|(l, v)| (*l, v.len())).collect::<Vec<_>>(),
            vec![
                (ScriptLang::Js, 2),
                (ScriptLang::Python, 1),
                (ScriptLang::Js, 1)
            ]
        );
        assert!(Segment::new("x", ScriptLang::Js, "  \n").is_none());
    }

    /// The measurement: what the shim adds to a script run - the run
    /// before this pass (`node -e <script>` / `python3 -c <script>` through
    /// tokio with `KLUDGE_CTX`, stdin closed) against `run_group` (the shim
    /// with the script as a segment, the payload on stdin). Interleaved,
    /// median of 30 (`cargo test -p kludge-tab-http probe_shim_overhead --
    /// --ignored --nocapture`).
    #[test]
    #[ignore]
    fn probe_shim_overhead() {
        use std::process::Stdio;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let vars = BTreeMap::new();
        let st = state();
        let ctx = context(&CtxIn {
            phase: "pre",
            name: "r",
            env_name: "dev",
            env_vars: &vars,
            state: &st,
            timeout_ms: 1,
            cwd: "/tmp",
            res: None,
        });
        let ctx_text = ctx.to_string();
        for (lang, program, flag, code) in [
            (ScriptLang::Js, "node", "-e", "let a = 1 + 1;"),
            (ScriptLang::Python, "python3", "-c", "a = 1 + 1"),
        ] {
            if !has(program) {
                println!("{program}: not on PATH, skipped");
                continue;
            }
            let n = 30;
            let before = || {
                let t = std::time::Instant::now();
                let out = rt
                    .block_on(async {
                        tokio::process::Command::new(program)
                            .arg(flag)
                            .arg(code)
                            .env("KLUDGE_CTX", &ctx_text)
                            .stdin(Stdio::null())
                            .stdout(Stdio::piped())
                            .stderr(Stdio::piped())
                            .output()
                            .await
                    })
                    .unwrap();
                assert!(out.status.success());
                t.elapsed()
            };
            let seg = Segment::new("r", lang, code).unwrap();
            let after = || {
                let t = std::time::Instant::now();
                let out = rt.block_on(run_group(lang, &[&seg], &ctx, &[]));
                assert_eq!(out.status, 0, "{out:?}");
                t.elapsed()
            };
            for _ in 0..3 {
                before();
                after();
            }
            let mut b: Vec<_> = Vec::new();
            let mut s: Vec<_> = Vec::new();
            for _ in 0..n {
                b.push(before());
                s.push(after());
            }
            b.sort();
            s.sort();
            let (bm, sm) = (b[n / 2], s[n / 2]);
            println!(
                "{program}: before {bm:?}  with the shim {sm:?}  added {:?} (median of {n})",
                sm.saturating_sub(bm)
            );
        }
    }
}
