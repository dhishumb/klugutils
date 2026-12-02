//! A window follows its daemon onto a new build.
//!
//! plyd hot-swaps in place (same pid, every shell kept), but the window
//! is a process of its own and stayed on the build it was started from:
//! fine while the protocol matched, and "lost plyd — quit and reopen" the
//! first time it didn't. So when the daemon answers a reconnect as another
//! build (its version differs from ours, or the `ply` installed where we
//! were started from is no longer the file this process runs), the window
//! re-executes itself in place on the installed `ply`: same pid, same
//! session, the same geometry and focused pane, handed over in the
//! environment (`PLY_FOLLOW_*`).
//!
//! Only into a binary that says, when asked `--version`, that it is the
//! daemon's release: a `ply` of any other release would meet the daemon
//! with a `Hello` it steps aside for. And at most once per daemon build:
//! the build tried is remembered in this process and carried across the
//! exec (`PLY_FOLLOWED`), so a binary that can't serve the daemon either
//! leaves the window up saying so, never in a loop of re-executions.

use std::collections::HashSet;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// The daemon build this process (or the one it re-executed from) last
/// followed: `<daemon version> <installed file id>`.
pub const ENV_FOLLOWED: &str = "PLY_FOLLOWED";
/// The window's size and place: `<w>,<h>,<maximized 0|1>[,<x>,<y>]`, in
/// physical pixels.
pub const ENV_GEOMETRY: &str = "PLY_FOLLOW_GEOMETRY";
/// `<pane id or ->,<had keyboard focus 0|1>`.
pub const ENV_FOCUS: &str = "PLY_FOLLOW_FOCUS";
/// Set only for a fullscreen window: `<followed>;<native|overlay>;<the
/// geometry it had before, as ENV_GEOMETRY, or nothing>`. A variable of
/// its own, not a field of ENV_GEOMETRY: a ply from before it reads
/// exactly three or five fields there and would drop the geometry whole.
/// It names the `PLY_FOLLOWED` it was written with, because a ply from
/// before it does not take it out of the environment: one such hop later
/// it would still be there, about a window that may no longer be
/// fullscreen, and is ignored. Fields after the third are a later ply's,
/// and ignored.
pub const ENV_FULLSCREEN: &str = "PLY_FOLLOW_FULLSCREEN";

const OWN_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Which file a path is, closely enough to tell an install apart: an
/// install writes a new file (new inode) and macOS re-signs it in place
/// (new size and mtime).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileId {
    dev: u64,
    ino: u64,
    len: u64,
    mtime: i64,
    mtime_nsec: i64,
}

impl FileId {
    pub fn of(path: &Path) -> Option<Self> {
        let m = std::fs::metadata(path).ok()?;
        Some(Self {
            dev: m.dev(),
            ino: m.ino(),
            len: m.size(),
            mtime: m.mtime(),
            mtime_nsec: m.mtime_nsec(),
        })
    }

    fn key(&self) -> String {
        format!(
            "{}:{}:{}:{}.{}",
            self.dev, self.ino, self.len, self.mtime, self.mtime_nsec
        )
    }
}

/// The window as it was, for the image that follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
    pub position: Option<(i32, i32)>,
}

impl Geometry {
    pub fn encode(&self) -> String {
        let mut s = format!(
            "{},{},{}",
            self.width,
            self.height,
            u8::from(self.maximized)
        );
        if let Some((x, y)) = self.position {
            s.push_str(&format!(",{x},{y}"));
        }
        s
    }

    pub fn decode(s: &str) -> Option<Self> {
        let f: Vec<&str> = s.split(',').collect();
        let (width, height) = (f.first()?.parse().ok()?, f.get(1)?.parse().ok()?);
        let maximized = match *f.get(2)? {
            "1" => true,
            "0" => false,
            _ => return None,
        };
        let position = match (f.get(3), f.get(4)) {
            (Some(x), Some(y)) => Some((x.parse().ok()?, y.parse().ok()?)),
            (None, None) => None,
            _ => return None,
        };
        if width == 0 || height == 0 || f.len() > 5 {
            return None;
        }
        Some(Self {
            width,
            height,
            maximized,
            position,
        })
    }
}

/// Which fullscreen a window was in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FullscreenKind {
    /// The window system's own (`Window::set_fullscreen`): on macOS a
    /// Space of its own, on X11 `_NET_WM_STATE_FULLSCREEN`.
    Native,
    /// macOS's simple fullscreen: the whole screen in the current Space.
    Overlay,
}

/// A fullscreen window, for the image that follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fullscreen {
    pub kind: FullscreenKind,
    /// Where it was before it went fullscreen, if this process saw it go.
    pub before: Option<Geometry>,
}

impl Fullscreen {
    /// ENV_FULLSCREEN's value, for the exec that carries `followed`.
    pub fn encode(&self, followed: &str) -> String {
        let kind = match self.kind {
            FullscreenKind::Native => "native",
            FullscreenKind::Overlay => "overlay",
        };
        let before = self.before.map(|g| g.encode()).unwrap_or_default();
        format!("{followed};{kind};{before}")
    }

    /// None unless it was written for this very exec (`followed`) and names
    /// a fullscreen this ply knows; a `before` that doesn't read is left out.
    pub fn decode(s: &str, followed: &str) -> Option<Self> {
        let mut f = s.split(';');
        if f.next()? != followed || followed.is_empty() {
            return None;
        }
        let kind = match f.next()? {
            "native" => FullscreenKind::Native,
            "overlay" => FullscreenKind::Overlay,
            _ => return None,
        };
        let before = f.next().and_then(Geometry::decode);
        Some(Self { kind, before })
    }
}

/// What the image this one re-executed from handed over.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inherited {
    pub followed: Option<String>,
    pub geometry: Option<Geometry>,
    pub pane: Option<u64>,
    pub active: Option<bool>,
    /// The window was fullscreen.
    pub fullscreen: Option<Fullscreen>,
}

impl Inherited {
    fn parse(
        followed: Option<String>,
        geometry: Option<String>,
        focus: Option<String>,
        fullscreen: Option<String>,
    ) -> Self {
        let (pane, active) = match focus.as_deref().and_then(|f| f.split_once(',')) {
            Some((p, a)) => (p.parse().ok(), Some(a == "1")),
            None => (None, None),
        };
        let followed = followed.filter(|k| !k.is_empty());
        let fullscreen = match (fullscreen.as_deref(), followed.as_deref()) {
            (Some(f), Some(k)) => Fullscreen::decode(f, k),
            _ => None,
        };
        Self {
            followed,
            geometry: geometry.as_deref().and_then(Geometry::decode),
            pane,
            active,
            fullscreen,
        }
    }

    /// Did this process start by following a daemon?
    pub fn is_follow(&self) -> bool {
        self.followed.is_some()
    }
}

/// Where this process was started from, and which file that was then.
static STARTUP: OnceLock<Option<(PathBuf, FileId)>> = OnceLock::new();
static INHERITED: OnceLock<Inherited> = OnceLock::new();
/// Daemon builds this process has tried to follow (and the one it was
/// started to follow): never twice.
static TRIED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

/// First thing in `main`, while there is one thread: note our own file,
/// and take the hand-over out of the environment so nothing this window
/// starts (a `restart now` relaunch) inherits it.
pub fn note_startup() {
    STARTUP.get_or_init(|| {
        let path = std::env::current_exe().ok()?;
        let id = FileId::of(&path)?;
        Some((path, id))
    });
    INHERITED.get_or_init(|| {
        let take = |k: &str| {
            let v = std::env::var(k).ok();
            // SAFETY: called first thing in `main`, before any thread exists.
            unsafe { std::env::remove_var(k) };
            v
        };
        let inherited = Inherited::parse(
            take(ENV_FOLLOWED),
            take(ENV_GEOMETRY),
            take(ENV_FOCUS),
            take(ENV_FULLSCREEN),
        );
        if let Some(k) = &inherited.followed {
            tried().insert(k.clone());
        }
        inherited
    });
}

pub fn inherited() -> &'static Inherited {
    INHERITED.get_or_init(Inherited::default)
}

fn tried() -> MutexGuard<'static, HashSet<String>> {
    TRIED.lock().unwrap_or_else(|e| e.into_inner())
}

/// The pure part of the decision.
#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    /// Same build as the daemon, or already tried this one.
    Stay,
    /// Re-execute on the installed binary, once it says it is `daemon`.
    Follow,
}

/// `replaced`: the file we were started from is no longer the one there.
/// `key` names the daemon build; `tried` holds the ones already followed.
pub fn decide(daemon: &str, replaced: bool, key: &str, tried: &HashSet<String>) -> Decision {
    if (daemon == OWN_VERSION && !replaced) || tried.contains(key) {
        Decision::Stay
    } else {
        Decision::Follow
    }
}

/// `ply 3.14.1` → `3.14.1`.
pub fn version_in(out: &str) -> Option<&str> {
    let line = out.lines().next()?.trim();
    let v = line.strip_prefix("ply ")?.trim();
    (!v.is_empty() && !v.contains(' ')).then_some(v)
}

/// Ask `path --version` and insist it is `daemon`'s release. Bounded, so
/// a wedged binary can't hang the window.
pub fn preflight(path: &Path, daemon: &str, timeout: Duration) -> Result<(), String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let mut child = Command::new(path)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("{} can't be run ({e})", path.display()))?;
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{} didn't answer --version", path.display()));
            }
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    };
    let mut out = String::new();
    if let Some(mut so) = child.stdout.take() {
        let _ = so.read_to_string(&mut out);
    }
    if !status.success() {
        return Err(format!("{} failed on --version ({status})", path.display()));
    }
    match version_in(&out) {
        Some(v) if v == daemon => Ok(()),
        Some(v) => Err(format!("{} is ply {v}", path.display())),
        None => Err(format!("{} doesn't say its version", path.display())),
    }
}

/// What the window should do about the daemon build it just met.
#[derive(Debug)]
pub enum Plan {
    Stay,
    /// Behind the daemon and can't follow; say so in the window.
    Behind(String),
    /// Re-execute on this binary, carrying `key` as `PLY_FOLLOWED`.
    Go {
        path: PathBuf,
        key: String,
    },
}

/// The daemon answered as `daemon` (its release). Decide, and on
/// `Follow` check the binary and remember the attempt.
pub fn plan(daemon: &str) -> Plan {
    let Some(Some((path, started))) = STARTUP.get() else {
        return if daemon == OWN_VERSION {
            Plan::Stay
        } else {
            Plan::Behind(format!(
                "plyd is now {daemon} and this window is ply {OWN_VERSION}"
            ))
        };
    };
    let now = FileId::of(path);
    let replaced = now != Some(*started);
    let key = format!(
        "{daemon} {}",
        now.map(|n| n.key()).unwrap_or_else(|| "missing".into())
    );
    if decide(daemon, replaced, &key, &tried()) == Decision::Stay {
        return Plan::Stay;
    }
    tried().insert(key.clone());
    match preflight(path, daemon, Duration::from_secs(5)) {
        Ok(()) => Plan::Go {
            path: path.clone(),
            key,
        },
        // Same release, a rebuild that isn't installed right: the window
        // still matches the daemon, so nothing to say.
        Err(e) if daemon == OWN_VERSION => {
            tracing::warn!(%e, "a new ply is installed but can't be followed");
            Plan::Stay
        }
        Err(e) => Plan::Behind(format!(
            "plyd is now {daemon}, this window is ply {OWN_VERSION}, and {e}"
        )),
    }
}

/// Replace this process with `path -f [attach <session>]`, handing over
/// the window. Returns only if the exec failed.
pub fn exec(
    path: &Path,
    key: &str,
    session: Option<&str>,
    geometry: Option<Geometry>,
    pane: Option<u64>,
    active: bool,
    fullscreen: Option<Fullscreen>,
) -> std::io::Error {
    use std::os::unix::process::CommandExt;
    let mut cmd = std::process::Command::new(path);
    cmd.arg("-f");
    if let Some(s) = session {
        cmd.args(["attach", s]);
    }
    cmd.env(ENV_FOLLOWED, key).env(
        ENV_FOCUS,
        format!(
            "{},{}",
            pane.map(|p| p.to_string()).unwrap_or_else(|| "-".into()),
            u8::from(active)
        ),
    );
    if let Some(g) = geometry {
        cmd.env(ENV_GEOMETRY, g.encode());
    }
    // Taken out of the environment at startup, so absent unless set here.
    if let Some(f) = fullscreen {
        cmd.env(ENV_FULLSCREEN, f.encode(key));
    }
    close_on_exec_from(3);
    cmd.exec()
}

/// Mark every descriptor from `first` up close-on-exec. Rust opens its
/// own that way, but a library's X or GPU connection left open would keep
/// the old window on screen next to the new one.
fn close_on_exec_from(first: i32) {
    let dir = if cfg!(target_os = "linux") {
        "/proc/self/fd"
    } else {
        "/dev/fd"
    };
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let fds: Vec<i32> = rd
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse().ok())
        .filter(|&fd| fd >= first)
        .collect();
    for fd in fds {
        // SAFETY: fcntl on an fd number; a closed one (the directory's own)
        // just fails.
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags >= 0 {
                libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
            }
        }
    }
}

/// `incompatible protocol: server=27 client=26 (plyd 3.15.0)` → `3.15.0`:
/// a daemon of another protocol can't send `Hello`, so it names its
/// release in the refusal (since 3.14.1).
pub fn daemon_in_refusal(e: &str) -> Option<&str> {
    let rest = &e[e.find("(plyd ")? + 6..];
    let v = &rest[..rest.find(')')?];
    (!v.is_empty() && !v.contains(' ')).then_some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(keys: &[&str]) -> HashSet<String> {
        keys.iter().map(|k| k.to_string()).collect()
    }

    #[test]
    fn follows_a_daemon_of_another_release_or_a_replaced_binary() {
        let none = set(&[]);
        assert_eq!(decide(OWN_VERSION, false, "k", &none), Decision::Stay);
        assert_eq!(decide("0.0.1", false, "k", &none), Decision::Follow);
        // Same release, but a new build of it was installed (a rebuild).
        assert_eq!(decide(OWN_VERSION, true, "k", &none), Decision::Follow);
        // Downwards too: an installer that switched back puts the old
        // ply back with the old plyd.
        assert_eq!(decide("0.0.1", true, "k", &none), Decision::Follow);
    }

    #[test]
    fn never_follows_the_same_daemon_build_twice() {
        let tried = set(&["9.9.9 1:2:3:4.5"]);
        assert_eq!(
            decide("9.9.9", true, "9.9.9 1:2:3:4.5", &tried),
            Decision::Stay
        );
        // Another build (a later install) is a new attempt.
        assert_eq!(
            decide("9.9.9", true, "9.9.9 1:2:3:9.9", &tried),
            Decision::Follow
        );
        assert_eq!(
            decide("9.9.10", true, "9.9.10 1:2:3:4.5", &tried),
            Decision::Follow
        );
    }

    #[test]
    fn the_image_that_followed_does_not_follow_again() {
        // What the exec'd image finds: PLY_FOLLOWED names the build it
        // followed, and that build is the daemon it meets.
        let inh = Inherited::parse(
            Some("9.9.9 1:2:3:4.5".into()),
            Some("800,600,0,10,20".into()),
            Some("7,1".into()),
            None,
        );
        assert!(inh.is_follow());
        let tried: HashSet<String> = inh.followed.iter().cloned().collect();
        assert_eq!(
            decide("9.9.9", true, "9.9.9 1:2:3:4.5", &tried),
            Decision::Stay
        );
        assert_eq!(inh.pane, Some(7));
        assert_eq!(inh.active, Some(true));
        assert_eq!(
            inh.geometry,
            Some(Geometry {
                width: 800,
                height: 600,
                maximized: false,
                position: Some((10, 20)),
            })
        );
        let plain = Inherited::parse(None, None, None, None);
        assert!(!plain.is_follow());
        assert_eq!(plain, Inherited::default());
        let no_pane = Inherited::parse(Some("k".into()), None, Some("-,0".into()), None);
        assert_eq!((no_pane.pane, no_pane.active), (None, Some(false)));
    }

    const KEY: &str = "3.16.2 64769:1234:15369576:1796218864.5";

    /// What a fullscreen window carries, and what reads back.
    #[test]
    fn fullscreen_round_trips() {
        let before = Geometry {
            width: 1150,
            height: 1419,
            maximized: false,
            position: Some((1408, 19)),
        };
        for f in [
            Fullscreen {
                kind: FullscreenKind::Native,
                before: Some(before),
            },
            Fullscreen {
                kind: FullscreenKind::Overlay,
                before: Some(Geometry {
                    maximized: true,
                    position: None,
                    ..before
                }),
            },
            // A window someone else put in: where it was is not known.
            Fullscreen {
                kind: FullscreenKind::Native,
                before: None,
            },
        ] {
            assert_eq!(Fullscreen::decode(&f.encode(KEY), KEY), Some(f));
        }
        assert_eq!(
            Fullscreen {
                kind: FullscreenKind::Native,
                before: Some(before)
            }
            .encode(KEY),
            format!("{KEY};native;1150,1419,0,1408,19")
        );
    }

    /// Missing, unknown and extra fields; and a value left over from an
    /// earlier exec (a ply from before this one doesn't take it out of
    /// the environment).
    #[test]
    fn fullscreen_is_read_only_for_its_own_exec() {
        let ok = |s: &str| Fullscreen::decode(s, KEY);
        // Missing: no kind, or nothing at all.
        assert_eq!(ok(""), None);
        assert_eq!(ok(KEY), None);
        assert_eq!(
            ok(&format!("{KEY};native")),
            Some(Fullscreen {
                kind: FullscreenKind::Native,
                before: None
            })
        );
        // Unknown kind (a later ply's): not entered.
        assert_eq!(ok(&format!("{KEY};borderless-game;800,600,0")), None);
        // Unknown fields after the third (a later ply's): ignored.
        assert_eq!(
            ok(&format!("{KEY};overlay;800,600,0;tab=3;x")),
            Some(Fullscreen {
                kind: FullscreenKind::Overlay,
                before: Some(Geometry {
                    width: 800,
                    height: 600,
                    maximized: false,
                    position: None
                })
            })
        );
        // A geometry that doesn't read: fullscreen still, place unknown.
        assert_eq!(
            ok(&format!("{KEY};native;0,0,9")),
            Some(Fullscreen {
                kind: FullscreenKind::Native,
                before: None
            })
        );
        // Written for another exec, or with no PLY_FOLLOWED to match.
        assert_eq!(ok("3.16.1 1:2:3:4.5;native;800,600,0"), None);
        assert_eq!(Fullscreen::decode(";native;800,600,0", ""), None);
    }

    /// Old and new ply hand each other the window: PLY_FOLLOW_GEOMETRY
    /// keeps the shape a ply from before reads (three or five fields), and
    /// the fullscreen rides beside it, honoured only with its PLY_FOLLOWED.
    #[test]
    fn old_and_new_hand_over_the_window() {
        let carried = Geometry {
            width: 2560,
            height: 1440,
            maximized: false,
            position: Some((0, 0)),
        };
        let fs = Fullscreen {
            kind: FullscreenKind::Native,
            before: None,
        };
        // New to new.
        let inh = Inherited::parse(
            Some(KEY.into()),
            Some(carried.encode()),
            Some("4,1".into()),
            Some(fs.encode(KEY)),
        );
        assert_eq!((inh.geometry, inh.fullscreen), (Some(carried), Some(fs)));
        // What a ply from before reads of it: exactly what it always got.
        assert_eq!(carried.encode().split(',').count(), 5);
        // Old to new: no fullscreen variable; the rest as ever.
        let inh = Inherited::parse(
            Some(KEY.into()),
            Some(carried.encode()),
            Some("4,1".into()),
            None,
        );
        assert_eq!((inh.geometry, inh.fullscreen), (Some(carried), None));
        // New to old to new: the old one left the variable in the
        // environment and followed another build; it is not this exec's.
        let inh = Inherited::parse(
            Some("3.16.3 9:9:9:9.9".into()),
            Some(carried.encode()),
            Some("4,1".into()),
            Some(fs.encode(KEY)),
        );
        assert_eq!(inh.fullscreen, None);
        // A relaunch (no PLY_FOLLOWED) never reads it either.
        let inh = Inherited::parse(None, None, None, Some(fs.encode(KEY)));
        assert_eq!(inh, Inherited::default());
    }

    #[test]
    fn geometry_round_trips_and_rejects_junk() {
        for g in [
            Geometry {
                width: 1280,
                height: 800,
                maximized: true,
                position: None,
            },
            Geometry {
                width: 640,
                height: 480,
                maximized: false,
                position: Some((-1920, 35)),
            },
        ] {
            assert_eq!(Geometry::decode(&g.encode()), Some(g));
        }
        for bad in [
            "",
            "1,2",
            "0,2,0",
            "1,2,x",
            "1,2,0,5",
            "1,2,0,5,6,7",
            "a,b,0",
        ] {
            assert_eq!(Geometry::decode(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn reads_the_version_line() {
        assert_eq!(version_in("ply 3.14.1\n"), Some("3.14.1"));
        assert_eq!(version_in("plyd 3.14.1\nhandoff 1\n"), None);
        assert_eq!(version_in("ply \n"), None);
        assert_eq!(version_in(""), None);
        assert_eq!(
            daemon_in_refusal("incompatible protocol: server=27 client=26 (plyd 3.15.0)"),
            Some("3.15.0")
        );
        assert_eq!(
            daemon_in_refusal("incompatible protocol: server=26 client=13"),
            None
        );
    }

    /// The binary is asked before anything is replaced: missing, broken,
    /// wedged or of another release, the window stays.
    #[test]
    fn preflight_insists_on_the_daemons_release() {
        let dir = std::env::temp_dir().join(format!("plyfollow{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = |name: &str, body: &str| {
            use std::os::unix::fs::PermissionsExt;
            let p = dir.join(name);
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        let t = Duration::from_secs(5);
        let good = script("good", "echo 'ply 9.9.9'");
        assert_eq!(preflight(&good, "9.9.9", t), Ok(()));
        let e = preflight(&good, "9.9.8", t).unwrap_err();
        assert!(e.ends_with("is ply 9.9.9"), "{e}");
        let broken = script("broken", "exit 1");
        assert!(
            preflight(&broken, "9.9.9", t)
                .unwrap_err()
                .contains("failed")
        );
        let junk = script("junk", "echo hello");
        assert!(
            preflight(&junk, "9.9.9", t)
                .unwrap_err()
                .contains("doesn't say")
        );
        let wedged = script("wedged", "exec sleep 30");
        let started = Instant::now();
        let e = preflight(&wedged, "9.9.9", Duration::from_millis(300)).unwrap_err();
        assert!(e.contains("didn't answer"), "{e}");
        assert!(started.elapsed() < Duration::from_secs(5));
        let e = preflight(&dir.join("missing"), "9.9.9", t).unwrap_err();
        assert!(e.contains("can't be run"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_file_at_the_path_is_a_new_build() {
        let dir = std::env::temp_dir().join(format!("plyfid{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("ply");
        std::fs::write(&p, b"one").unwrap();
        let a = FileId::of(&p).unwrap();
        assert_eq!(FileId::of(&p), Some(a));
        // What install(1) does: a new file in its place.
        std::fs::remove_file(&p).unwrap();
        std::fs::write(dir.join("other"), b"keep the old inode busy").unwrap();
        std::fs::write(&p, b"two!").unwrap();
        assert_ne!(FileId::of(&p), Some(a));
        assert_eq!(FileId::of(&dir.join("gone")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
