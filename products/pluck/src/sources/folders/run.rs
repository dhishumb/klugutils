//! A git (or gh) operation run in the panel's run view (Unreleased), as a
//! make target runs (`issei/launch.rs`, `RunKind::Make`): each step's
//! output streams in as it comes, the child leads a process group of its
//! own with stdin closed and `git::safe_env`, `Ctrl+k` sends that group
//! one SIGTERM (git removes its lock files on it), and the end line says
//! the exit and the time. A failed step ends the run (nothing after it
//! runs) and a sentence from `git::explain` says what to do. The log has
//! each step's verb, exit code and time, never its output.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use super::git::{self, Git};
use super::pr;
use crate::command::{self, Failure, Pipe};
use crate::sources::cli::{strip_ansi, took};
use crate::sources::{Body, RunState, Span};

/// One step of a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// `git <args>` (after the `-c` options every call has).
    Git(Vec<String>),
    /// A commit of what is staged: signing checked first (`git` docs),
    /// then `git commit --message=…`.
    Commit { summary: String, body: String },
    /// `stash@{n}` must still be this commit (a stash made meanwhile
    /// renumbers them): else nothing more runs.
    CheckStash { name: String, sha: String },
    /// `git check-ref-format --branch <name>` must accept it.
    CheckBranch(String),
    /// `gh <args>` with `GH_HOST`.
    Gh(Vec<String>),
}

impl Step {
    /// The line the run view shows for it (`$ git push`).
    pub fn shown(&self) -> String {
        let line = match self {
            Step::Git(a) => format!("git {}", a.join(" ")),
            Step::Commit { summary, body } => {
                let mut l = format!("git commit --message={summary}");
                if !body.trim().is_empty() {
                    l.push_str(" --message=…");
                }
                l
            }
            Step::CheckStash { name, .. } => format!("(check {name} is the stash listed)"),
            Step::CheckBranch(n) => format!("git check-ref-format --branch {n}"),
            Step::Gh(a) => {
                // A body can be long: its first words only.
                let a: Vec<String> = a
                    .iter()
                    .map(|x| match x.strip_prefix("--body=") {
                        Some(b) if b.chars().count() > 40 => {
                            format!("--body={}…", b.chars().take(40).collect::<String>())
                        }
                        _ => x.clone(),
                    })
                    .collect();
                format!("gh {}", a.join(" "))
            }
        };
        format!("$ {}", git::redact_line(&line))
    }
}

/// A run's output so far.
#[derive(Default)]
pub struct RunOut {
    /// (text, dim).
    pub lines: Vec<(String, bool)>,
    partial: [Vec<u8>; 2],
    bytes: usize,
    pub dropped: bool,
    /// The end line; None while it runs.
    pub end: Option<String>,
    pub ok: bool,
    /// A stop was asked for.
    pub stopping: bool,
    /// The pull request `gh pr create` made.
    pub url: Option<String>,
    /// All a failed step said, for `explain`.
    said: String,
}

/// Most bytes of output kept; past it the oldest lines go.
const CAP: usize = 512 * 1024;

impl RunOut {
    pub fn push(&mut self, text: String, dim: bool) {
        self.bytes += text.len() + 1;
        self.lines.push((text, dim));
        while self.bytes > CAP && self.lines.len() > 1 {
            let (t, _) = self.lines.remove(0);
            self.bytes -= t.len() + 1;
            self.dropped = true;
        }
    }

    fn take(&mut self, pipe: Pipe, b: &[u8]) {
        let i = usize::from(pipe == Pipe::Err);
        self.partial[i].extend_from_slice(b);
        while let Some(nl) = self.partial[i].iter().position(|&c| c == b'\n') {
            let line: Vec<u8> = self.partial[i].drain(..=nl).collect();
            self.line(&line[..line.len() - 1]);
        }
    }

    fn flush(&mut self) {
        for i in 0..2 {
            if !self.partial[i].is_empty() {
                let l = std::mem::take(&mut self.partial[i]);
                self.line(&l);
            }
        }
    }

    /// A line as a terminal would end up showing it: git's progress
    /// rewrites itself with `\r`, so the last part stays.
    fn line(&mut self, raw: &[u8]) {
        let t = String::from_utf8_lossy(raw);
        let t = t.trim_end_matches('\r');
        let t = t.rsplit('\r').next().unwrap_or(t);
        let t = git::redact_line(&strip_ansi(t));
        if self.said.len() < 64 * 1024 {
            self.said.push_str(&t);
            self.said.push('\n');
        }
        self.push(t, false);
    }
}

/// A run for a repository.
pub struct Run {
    pub title: String,
    pub since: Instant,
    pub stop: Arc<AtomicBool>,
    pub out: Arc<Mutex<RunOut>>,
}

pub fn lock(m: &Mutex<RunOut>) -> std::sync::MutexGuard<'_, RunOut> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Run {
    pub fn new(title: String) -> Run {
        Run {
            title,
            since: Instant::now(),
            stop: Arc::new(AtomicBool::new(false)),
            out: Arc::new(Mutex::new(RunOut::default())),
        }
    }

    pub fn running(&self) -> bool {
        lock(&self.out).end.is_none()
    }

    /// `Ctrl+k`: one SIGTERM to the step's group (none sent twice).
    pub fn ask_stop(&self) -> bool {
        let mut o = lock(&self.out);
        if o.end.is_some() || o.stopping {
            return false;
        }
        o.stopping = true;
        self.stop.store(true, Ordering::Relaxed);
        true
    }

    /// Its run view's body.
    pub fn body(&self) -> Body {
        let o = lock(&self.out);
        let mut spans = Vec::new();
        if o.dropped {
            spans.push(Span::dim("… earlier output dropped\n"));
        }
        for (t, dim) in &o.lines {
            let s = format!("{t}\n");
            spans.push(if *dim { Span::dim(s) } else { Span::plain(s) });
        }
        let run = Some(match &o.end {
            Some(e) => RunState::Done(e.clone()),
            None if o.stopping => RunState::Done("stopping…".into()),
            None => RunState::Running { since: self.since },
        });
        Body::Rich {
            spans,
            truncated: false,
            run,
        }
    }
}

/// What a run needs, taken to its thread.
pub struct Job {
    pub git: Git,
    pub gh: Option<PathBuf>,
    pub host: String,
    pub cwd: PathBuf,
    pub steps: Vec<Step>,
}

/// Run `job`'s steps into `out`, one after the other, the first failure
/// ending it; the end line and whether it went through. Blocking.
pub fn run_steps(job: &Job, stop: &AtomicBool, out: &Mutex<RunOut>) -> bool {
    let t = Instant::now();
    let mut ok = true;
    let mut failed_line: Option<String> = None;
    for step in &job.steps {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        lock(out).push(step.shown(), true);
        lock(out).said.clear();
        match one_step(job, step, stop, out) {
            Ok(()) => {}
            Err(e) => {
                ok = false;
                failed_line = Some(e);
                break;
            }
        }
    }
    let mut o = lock(out);
    o.flush();
    let stopped = stop.load(Ordering::Relaxed);
    let took_ = took(t.elapsed());
    let end = match (&failed_line, stopped) {
        (_, true) => format!("stopped · {took_}"),
        (None, false) => format!("done · {took_}"),
        (Some(e), false) => format!("{e} · {took_}"),
    };
    if !ok && !stopped {
        let said = o.said.clone();
        if let Some(why) = git::explain(&said, &job.host) {
            o.push(String::new(), false);
            o.push(why, false);
        }
    }
    o.ok = ok && !stopped;
    o.end = Some(end);
    o.ok
}

/// One step; Err: the end line's words (`exit 1`).
fn one_step(job: &Job, step: &Step, stop: &AtomicBool, out: &Mutex<RunOut>) -> Result<(), String> {
    match step {
        Step::Git(args) => stream(
            job,
            &job.git.bin,
            &job.git.argv(args),
            &job.git.env,
            stop,
            out,
        ),
        Step::Commit { summary, body } => {
            let mut pre: Vec<String> = Vec::new();
            let sign = git::signing(
                job.git.config(&job.cwd, "commit.gpgsign").as_deref(),
                job.git.config(&job.cwd, "gpg.format").as_deref(),
            );
            match sign {
                Some("x509") => {
                    let l = "this repository signs commits with X.509, which Pluck does not \
                             run: commit in a terminal";
                    lock(out).push(l.into(), false);
                    return Err("not committed".into());
                }
                // SSH signing with a signer of its own (1Password's
                // `op-ssh-sign` asks in a window of its own): not run.
                // The default `ssh-keygen` asks through `SSH_ASKPASS`,
                // which fails.
                Some("ssh") if job.git.config(&job.cwd, "gpg.ssh.program").is_some() => {
                    let l = "this repository signs commits with its own SSH signer \
                             (gpg.ssh.program), which may ask in a window: commit in a terminal";
                    lock(out).push(l.into(), false);
                    return Err("not committed".into());
                }
                Some("openpgp") => {
                    let real = job
                        .git
                        .config(&job.cwd, "gpg.openpgp.program")
                        .or_else(|| job.git.config(&job.cwd, "gpg.program"))
                        .unwrap_or_else(|| "gpg".into());
                    // Pluck's private 0700 folder (`outside::dir`), made
                    // only when a signed commit needs it.
                    let dir = match job.git.wrapper_dir.clone() {
                        Some(d) => d,
                        None => crate::outside::dir()?,
                    };
                    let w = git::gpg_wrapper(&dir, &real)?;
                    lock(out).push(
                        "(signed with your gpg; it is told never to ask for a passphrase)".into(),
                        true,
                    );
                    pre.push("-c".into());
                    pre.push(format!("gpg.program={}", w.display()));
                }
                _ => {}
            }
            pre.extend(git::commit_args(summary, body));
            stream(
                job,
                &job.git.bin,
                &job.git.argv(&pre),
                &job.git.env,
                stop,
                out,
            )
        }
        Step::CheckStash { name, sha } => {
            let got = job.git.read(
                &job.cwd,
                &["rev-parse", "--verify", "--quiet", name],
                git::QUICK,
            );
            if got.as_deref().map(str::trim) == Ok(sha.as_str()) {
                Ok(())
            } else {
                lock(out).push(
                    format!("{name} is no longer the stash listed: the list is read again"),
                    false,
                );
                Err("nothing done".into())
            }
        }
        Step::CheckBranch(n) => {
            match job.git.read(
                &job.cwd,
                &git::check_ref_args(n)
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
                git::QUICK,
            ) {
                Ok(_) => Ok(()),
                Err(_) => {
                    lock(out).push(format!("{n:?} is not a branch name git takes"), false);
                    Err("nothing done".into())
                }
            }
        }
        Step::Gh(args) => {
            let Some(gh) = job.gh.as_deref() else {
                return Err("no gh".into());
            };
            let mut env = job.git.env.clone();
            env.push(("GH_HOST".into(), job.host.clone()));
            let r = stream(job, gh, args, &env, stop, out);
            if r.is_ok() && args.get(1).map(String::as_str) == Some("create") {
                let mut o = lock(out);
                let said = o.said.clone();
                o.url = pr::created_url(&said);
            }
            r
        }
    }
}

fn stream(
    job: &Job,
    bin: &Path,
    argv: &[String],
    env: &[(String, String)],
    stop: &AtomicBool,
    out: &Mutex<RunOut>,
) -> Result<(), String> {
    let a: Vec<&str> = argv.iter().map(String::as_str).collect();
    let verb = verb(argv);
    let t = Instant::now();
    let (code, r) = command::stream_group_env(
        bin,
        &a,
        env,
        &git::UNSET,
        &job.cwd,
        stop,
        &mut |_| {},
        &mut |pipe, b| lock(out).take(pipe, b),
    );
    lock(out).flush();
    let ms = t.elapsed().as_millis();
    let code_s = code.map_or("-".to_string(), |c| c.to_string());
    say!("folders: {verb} exit {code_s} in {ms} ms");
    match r {
        Ok(()) => Ok(()),
        Err(Failure::Spawn(e)) => {
            lock(out).push(format!("did not start: {e}"), false);
            Err("did not start".into())
        }
        Err(_) if stop.load(Ordering::Relaxed) => Err("stopped".into()),
        Err(_) => Err(match code {
            Some(c) => format!("exit {c}"),
            None => "ended by a signal".into(),
        }),
    }
}

/// `git push`, `gh pr create`: the program and the first word that is
/// not one of the `-c` options (what the log names a call by).
fn verb(argv: &[String]) -> String {
    let mut it = argv.iter();
    let mut words = Vec::new();
    while let Some(a) = it.next() {
        if a == "-c" {
            it.next();
            continue;
        }
        if a.starts_with("--") {
            continue;
        }
        words.push(a.as_str());
        if words.len() == 2 {
            break;
        }
    }
    words.join(" ")
}
