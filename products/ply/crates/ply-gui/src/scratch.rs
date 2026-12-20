//! Scratch daemons for this crate's tests: a real plyd under a short
//! `/tmp/p{pid}g{tag}` dir of its own (`XDG_RUNTIME_DIR` and
//! `PLY_STATE_DIR` both), never the user's, killed and removed on drop.
//! A client here always says this build's `Hello`.

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use ply_protocol::{
    ClientMsg, Hello, PROTOCOL_VERSION, PaneId, ServerMsg, read_frame, write_frame,
};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};

/// A binary from the workspace's target directory: the nearest directory
/// above this test that holds one (cargo files test executables at
/// different depths across versions).
pub fn workspace_bin(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    exe.ancestors()
        .skip(1)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("build {name} first: cargo build --workspace"))
}

/// A stand-in for `ssh`, in `at`: it notes its arguments, how often it
/// ran and its pid, then becomes this build's `ply __bridge` on the
/// "remote" machine whose runtime dir is `remote` — what the real ssh
/// runs on the far side. No network, no ssh. Once a `says` file is in
/// `at`, it fails as ssh does instead: that on stderr, exit 255. While an
/// `away` file is in `at`, the bridge looks for plyd in `at/empty`, where
/// none ever runs: the host answers, its plyd doesn't (stopped, or
/// restarting).
pub fn fake_ssh(at: &std::path::Path, remote: &std::path::Path) -> crate::client::Ssh {
    use std::os::unix::fs::PermissionsExt;
    let script = at.join("ssh");
    let ply = workspace_bin("ply");
    std::fs::create_dir_all(at.join("empty")).unwrap();
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{d}/argv'\necho run >> '{d}/count'\necho $$ > '{d}/ssh.pid'\n\
             if [ -f '{d}/says' ]; then cat '{d}/says' >&2; exit 255; fi\n\
             R='{r}'; if [ -f '{d}/away' ]; then R='{d}/empty'; fi\n\
             exec env -u HOME XDG_RUNTIME_DIR=\"$R\" PLY_STATE_DIR=\"$R\" PLY_CONFIG=\"$R/config.toml\" '{ply}' __bridge\n",
            d = at.display(),
            r = remote.display(),
            ply = ply.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut ssh = crate::client::Ssh::new(crate::remote::Host {
        label: "box".into(),
        dest: "me@box".into(),
        ply: "ply".into(),
    });
    ssh.program = script.into_os_string();
    ssh
}

pub struct Daemon {
    child: Child,
    pub dir: PathBuf,
}

impl Daemon {
    /// Start one and wait until it serves: its socket and its version
    /// file (written just before it accepts) are both there.
    pub async fn start(tag: &str) -> Self {
        let dir = PathBuf::from(format!("/tmp/p{:x}g{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = std::fs::File::create(dir.join("plyd.log")).unwrap();
        let child = Command::new(workspace_bin("plyd"))
            .env("XDG_RUNTIME_DIR", &dir)
            .env("PLY_STATE_DIR", &dir)
            .env("PLY_NO_RC", "1")
            .env("SHELL", "/bin/sh")
            .env("PLY_CONFIG", dir.join("config.toml"))
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("HOME")
            .env_remove("PLYD_EXEC_PATH")
            .stdin(Stdio::null())
            .stdout(Stdio::from(log.try_clone().unwrap()))
            .stderr(Stdio::from(log))
            .spawn()
            .expect("spawn plyd");
        let d = Daemon { child, dir };
        for _ in 0..400 {
            if d.sock().exists() && d.version_file().exists() {
                return d;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("plyd never came up; log:\n{}", d.log());
    }

    pub fn sock(&self) -> PathBuf {
        self.dir.join("ply/sock")
    }

    pub fn version_file(&self) -> PathBuf {
        self.dir.join("ply/version")
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    pub fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("plyd.log")).unwrap_or_default()
    }

    /// A direct client, greeted with this build's `Hello`.
    pub async fn client(&self) -> Client {
        let stream = UnixStream::connect(self.sock()).await.expect("connect");
        let (r, mut w) = stream.into_split();
        write_frame(
            &mut w,
            &ClientMsg::Hello(Hello {
                version: env!("CARGO_PKG_VERSION").into(),
                protocol_version: PROTOCOL_VERSION,
            }),
        )
        .await
        .unwrap();
        let mut c = Client { r, w };
        let reply = c.next().await;
        assert!(matches!(reply, ServerMsg::Hello(_)), "got {reply:?}");
        c
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub struct Client {
    r: OwnedReadHalf,
    w: OwnedWriteHalf,
}

impl Client {
    pub async fn send(&mut self, msg: &ClientMsg) {
        write_frame(&mut self.w, msg).await.unwrap();
    }

    pub async fn next(&mut self) -> ServerMsg {
        tokio::time::timeout(Duration::from_secs(10), read_frame(&mut self.r))
            .await
            .expect("timed out waiting for a frame")
            .expect("a frame")
    }

    /// Wait for `Attached`: the focused pane.
    pub async fn attached(&mut self) -> PaneId {
        loop {
            if let ServerMsg::Attached { layout, .. } = self.next().await {
                return layout.focused;
            }
        }
    }

    /// Both halves: dropping the write half would read as a hang-up to
    /// plyd, so the caller keeps it while it reads.
    pub fn into_halves(self) -> (OwnedReadHalf, OwnedWriteHalf) {
        (self.r, self.w)
    }
}
