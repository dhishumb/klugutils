//! The update check: once a day per server, on a worker thread, ask the
//! install checkout's remote for its tags (`git ls-remote --tags`) and,
//! when a `vX.Y.Z` newer than the running version exists, show one line
//! on the status row until it is dismissed:
//!
//! `v3.40.0 available: git fetch --tags && git checkout v3.40.0 &&
//! ./scripts/install.sh --upgrade`
//!
//! Which remote: `[ui] update_remote` when set (a URL or a path), else the
//! `origin` of the checkout `scripts/install.sh` recorded in
//! `~/.kludge/install.json` (`{"checkout": "/path"}`). Neither: no check.
//! `[ui] update_check = false`: no check. No network, a bad remote, a
//! timeout (60 s): nothing shown; one line in the server log.
//!
//! Server-wide (`Services::update`): one check a day however many
//! sessions run, and a dismissal hides the line in every session (for
//! that version - a newer one shows again). `kludge --check-update` runs
//! the same check now and prints the line.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

/// How often a server checks.
pub const INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
/// How long one `git ls-remote` may take.
const TIMEOUT: Duration = Duration::from_secs(60);

/// A release version.
pub type Version = (u64, u64, u64);

/// Where to ask.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Remote {
    /// A URL or a path, asked directly.
    Url(String),
    /// A checkout: its `origin`.
    Checkout(PathBuf),
}

/// `[ui] update_remote`, else the checkout `install.json` names (when it
/// still exists).
pub fn remote_for(configured: &str, install_json: Option<&Path>) -> Option<Remote> {
    if !configured.trim().is_empty() {
        return Some(Remote::Url(configured.trim().to_string()));
    }
    let text = std::fs::read_to_string(install_json?).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let dir = PathBuf::from(v.get("checkout")?.as_str()?);
    dir.is_dir().then_some(Remote::Checkout(dir))
}

/// `install.json` in the data dir (`~/.klugutils/data/kludge`, before
/// the move `~/.kludge`), where `scripts/install.sh` writes it.
pub fn install_json_path() -> Option<PathBuf> {
    crate::paths::data_dir()
        .ok()
        .map(|d| d.join("install.json"))
}

/// `X.Y.Z` (a leading `v` allowed, a pre-release suffix refused).
pub fn parse_version(s: &str) -> Option<Version> {
    let s = s.strip_prefix('v').unwrap_or(s);
    let mut it = s.split('.');
    let v = (
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
    );
    it.next().is_none().then_some(v)
}

/// The newest `vX.Y.Z` tag in `git ls-remote --tags` output.
pub fn newest_tag(ls_remote: &str) -> Option<Version> {
    ls_remote
        .lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        .filter_map(|r| r.strip_prefix("refs/tags/"))
        .map(|t| t.strip_suffix("^{}").unwrap_or(t))
        .filter(|t| t.starts_with('v'))
        .filter_map(parse_version)
        .max()
}

/// The status-row line for `v`.
pub fn notice_text(v: Version) -> String {
    let tag = format!("v{}.{}.{}", v.0, v.1, v.2);
    format!(
        "{tag} available: git fetch --tags && git checkout {tag} && ./scripts/install.sh --upgrade"
    )
}

/// Run `git ls-remote --tags` against `remote` (60 s at most). Kludge's
/// own helper: no session's child env.
pub fn ls_remote(remote: &Remote) -> Result<String, String> {
    let mut cmd = Command::new("git");
    match remote {
        Remote::Url(u) => {
            // A value from the config (or an imported bundle) is a
            // repository, never an option: `--upload-pack=<cmd>` would run
            // a command on every daily check.
            if u.starts_with('-') {
                return Err("[ui] update_remote: not a repository (starts with -)".into());
            }
            cmd.args(["ls-remote", "--tags", "--", u]);
        }
        Remote::Checkout(dir) => {
            cmd.arg("-C")
                .arg(dir)
                .args(["ls-remote", "--tags", "origin"]);
        }
    }
    // Never stop to ask for a password: no tty here, and a prompt would
    // hang the worker.
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("git: {e}"))?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() > TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("git ls-remote timed out".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(e.to_string()),
        }
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        // It becomes a server-log line: a URL's credential never in it.
        return Err(kludge_storage::mask_text(
            err.lines().next().unwrap_or("git ls-remote failed"),
        )
        .0);
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// One check: the newer version, if any.
pub fn check(remote: &Remote, current: &str) -> Result<Option<Version>, String> {
    let cur = parse_version(current).ok_or_else(|| format!("unparsable version {current}"))?;
    let tags = ls_remote(remote)?;
    Ok(newest_tag(&tags).filter(|v| *v > cur))
}

/// Due when it never ran or ran `INTERVAL` ago (a clock that went back
/// counts as due).
pub fn due(last: Option<SystemTime>, now: SystemTime) -> bool {
    match last {
        None => true,
        Some(t) => now.duration_since(t).map(|d| d >= INTERVAL).unwrap_or(true),
    }
}

#[derive(Default)]
struct State {
    /// When the last check started (in-memory: once per server per day).
    last: Option<SystemTime>,
    running: bool,
    /// The newer version found, if any.
    newer: Option<Version>,
    /// The version the user dismissed.
    dismissed: Option<Version>,
    /// Checks started (tests).
    started: u64,
}

/// The server's update check (`Services::update`).
pub struct UpdateCheck {
    state: Mutex<State>,
    /// Never checks. Every `Services` a test builds starts this way, so no
    /// test session asks the user's install checkout over the network;
    /// [`UpdateCheck::live`] is the one that checks.
    off: bool,
}

impl Default for UpdateCheck {
    fn default() -> Self {
        Self {
            state: Mutex::new(State::default()),
            off: cfg!(test),
        }
    }
}

impl UpdateCheck {
    /// A check that runs: what `Default` builds outside tests, for the
    /// tests that drive a real check against a local remote.
    #[cfg(test)]
    pub fn live() -> Self {
        Self {
            state: Mutex::new(State::default()),
            off: false,
        }
    }

    /// Start a check on a worker when one is due (`now`: the injected
    /// clock). Cheap when nothing is due: one lock. Returns whether one
    /// started.
    pub fn maybe_start(
        self: &std::sync::Arc<Self>,
        now: SystemTime,
        enabled: bool,
        remote: impl FnOnce() -> Option<Remote>,
        current: &str,
    ) -> bool {
        let me = self.clone();
        let Some(remote) = self.claim(now, enabled, remote) else {
            return false;
        };
        let current = current.to_string();
        let spawned = std::thread::Builder::new()
            .name("kludge-update-check".into())
            .spawn(move || me.run(&remote, &current));
        if spawned.is_err() {
            self.state.lock().unwrap_or_else(|e| e.into_inner()).running = false;
        }
        true
    }

    /// Mark a check started when one is due and a remote is known.
    fn claim(
        &self,
        now: SystemTime,
        enabled: bool,
        remote: impl FnOnce() -> Option<Remote>,
    ) -> Option<Remote> {
        if !enabled || self.off {
            return None;
        }
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.running || !due(st.last, now) {
            return None;
        }
        // Counted as a check even with no remote: no re-reading
        // `install.json` every loop.
        st.last = Some(now);
        let remote = remote()?;
        st.running = true;
        st.started += 1;
        Some(remote)
    }

    fn run(&self, remote: &Remote, current: &str) {
        let r = check(remote, current);
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.running = false;
        match r {
            Ok(v) => st.newer = v,
            Err(e) => eprintln!("kludge server: update check: {e}"),
        }
    }

    /// The status-row line, unless dismissed.
    pub fn notice(&self) -> Option<String> {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.newer
            .filter(|v| st.dismissed != Some(*v))
            .map(notice_text)
    }

    /// Hide the line (for this version).
    pub fn dismiss(&self) -> bool {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let had = st.newer.is_some() && st.dismissed != st.newer;
        st.dismissed = st.newer;
        had
    }

    /// Pretend a check found `v` (tests).
    #[cfg(test)]
    pub fn set_newer(&self, v: Version) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).newer = Some(v);
    }

    /// A check is in flight (tests).
    #[cfg(test)]
    pub fn running(&self) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).running
    }

    /// Checks started (tests).
    #[cfg(test)]
    pub fn started(&self) -> u64 {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).started
    }
}

/// `kludge --check-update`: ask now and say what was found.
pub fn cli(configured_remote: &str) -> Result<String, String> {
    let install = install_json_path();
    let Some(remote) = remote_for(configured_remote, install.as_deref()) else {
        return Err(
            "no remote to ask: set [ui] update_remote, or install with ./scripts/install.sh (it records ~/.kludge/install.json)"
                .into(),
        );
    };
    let current = env!("CARGO_PKG_VERSION");
    Ok(match check(&remote, current)? {
        Some(v) => notice_text(v),
        None => format!("kludge {current} is up to date"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn git(dir: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }

    /// A bare repo with `tags`, cloned from a work repo; and a checkout
    /// cloned from the bare one (its `origin`).
    fn fake_remote(name: &str, tags: &[&str]) -> (PathBuf, PathBuf, PathBuf) {
        let base =
            std::env::temp_dir().join(format!("kludge-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let work = base.join("work");
        std::fs::create_dir_all(&work).unwrap();
        git(&work, &["init", "-q"]);
        std::fs::write(work.join("f"), "x").unwrap();
        git(&work, &["add", "f"]);
        git(&work, &["commit", "-q", "-m", "x"]);
        for t in tags {
            git(&work, &["tag", "-a", t, "-m", t]);
        }
        git(&base, &["clone", "-q", "--bare", "work", "remote.git"]);
        git(&base, &["clone", "-q", "remote.git", "checkout"]);
        (base.clone(), base.join("remote.git"), base.join("checkout"))
    }

    fn settle(u: &UpdateCheck) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while u.running() {
            assert!(Instant::now() < deadline, "check never finished");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn tags_and_versions() {
        let out = "a\trefs/tags/v3.9.0\nb\trefs/tags/v3.10.0\nc\trefs/tags/v3.10.0^{}\nd\trefs/tags/nightly\ne\trefs/tags/v4.0.0-rc1\n";
        assert_eq!(
            newest_tag(out),
            Some((3, 10, 0)),
            "numeric, not lexical; rc skipped"
        );
        assert_eq!(parse_version("3.33.0"), Some((3, 33, 0)));
        assert_eq!(newest_tag(""), None);
        assert_eq!(
            notice_text((3, 40, 0)),
            "v3.40.0 available: git fetch --tags && git checkout v3.40.0 && ./scripts/install.sh --upgrade"
        );
    }

    /// Plan test 4: a newer tag on a fake remote (a local bare repo)
    /// yields the line; the same version yields nothing; no remote yields
    /// nothing; once per day by the injected clock; dismiss hides it.
    #[test]
    fn a_newer_tag_shows_once_a_day_until_dismissed() {
        let (base, remote, checkout) = fake_remote("newer", &["v1.0.0", "v1.2.0"]);
        let u = Arc::new(UpdateCheck::live());
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let r = Remote::Url(remote.display().to_string());
        assert!(u.maybe_start(t0, true, || Some(r.clone()), "1.0.0"));
        settle(&u);
        assert_eq!(
            u.notice().as_deref(),
            Some(notice_text((1, 2, 0))).as_deref()
        );
        // Within the day: no second check.
        assert!(!u.maybe_start(
            t0 + Duration::from_secs(3600),
            true,
            || Some(r.clone()),
            "1.0.0"
        ));
        assert_eq!(u.started(), 1);
        // Dismissed: gone.
        assert!(u.dismiss());
        assert_eq!(u.notice(), None);
        // A day later: checks again; the same version stays dismissed.
        assert!(u.maybe_start(t0 + INTERVAL, true, || Some(r.clone()), "1.0.0"));
        settle(&u);
        assert_eq!(u.notice(), None);

        // Already on the newest: nothing.
        let same = Arc::new(UpdateCheck::live());
        same.maybe_start(t0, true, || Some(r.clone()), "1.2.0");
        settle(&same);
        assert_eq!(same.notice(), None);

        // No remote: nothing, and no re-check until the next day.
        let none = Arc::new(UpdateCheck::live());
        assert!(!none.maybe_start(t0, true, || None, "1.0.0"));
        assert_eq!(none.notice(), None);
        assert!(!none.maybe_start(
            t0 + Duration::from_secs(1),
            true,
            || Some(r.clone()),
            "1.0.0"
        ));

        // Turned off: never.
        let off = Arc::new(UpdateCheck::live());
        assert!(!off.maybe_start(t0, false, || Some(r.clone()), "1.0.0"));

        // A remote that isn't one: nothing shown.
        let bad = Arc::new(UpdateCheck::live());
        bad.maybe_start(
            t0,
            true,
            || Some(Remote::Url(base.join("nope").display().to_string())),
            "1.0.0",
        );
        settle(&bad);
        assert_eq!(bad.notice(), None);

        // The install checkout's origin, through install.json.
        let json = base.join("install.json");
        std::fs::write(
            &json,
            format!("{{\"checkout\": \"{}\"}}", checkout.display()),
        )
        .unwrap();
        let from_install = remote_for("", Some(&json)).unwrap();
        assert_eq!(from_install, Remote::Checkout(checkout.clone()));
        assert_eq!(check(&from_install, "1.1.9").unwrap(), Some((1, 2, 0)));
        assert_eq!(remote_for("  ", Some(&base.join("missing.json"))), None);
        assert_eq!(
            remote_for("https://x/y", None),
            Some(Remote::Url("https://x/y".into()))
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn due_is_daily() {
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(10_000_000);
        assert!(due(None, t));
        assert!(!due(Some(t), t + Duration::from_secs(60)));
        assert!(due(Some(t), t + INTERVAL));
        assert!(due(Some(t + Duration::from_secs(60)), t), "clock went back");
    }
}
