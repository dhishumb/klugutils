//! A child process with a deadline. The main thread runs a few short
//! commands and waits for them (`tatamid --version` before a hot swap,
//! `tatami service enable`); one that hangs must not hang the window
//! manager with it, so each is killed when its time is up.

use std::io::Read;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// What a child that finished in time printed.
pub struct Output {
    pub status: ExitStatus,
    pub stdout: String,
    pub stderr: String,
}

/// Run `cmd` (standard input closed, both outputs captured) and wait at
/// most `timeout` for it, killed when the time is up. Its outputs are
/// read on threads of their own, so a chatty child cannot fill a pipe and
/// block, and they are given only what is left of the time: a grandchild
/// that keeps a pipe open (a command that backgrounds something) does
/// not keep us waiting either.
pub fn output_within(cmd: &mut Command, timeout: Duration) -> Result<Output, String> {
    output_capped(cmd, timeout, usize::MAX)
}

/// `output_within`, keeping at most `cap` bytes of each output: the rest
/// is read and dropped, so a command that prints without end costs
/// neither memory nor a blocked pipe.
pub fn output_capped(cmd: &mut Command, timeout: Duration, cap: usize) -> Result<Output, String> {
    let deadline = Instant::now() + timeout;
    let name = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{name}: {e}"))?;
    let out = pipe(child.stdout.take().map(|s| Box::new(s) as _), cap);
    let err = pipe(child.stderr.take().map(|s| Box::new(s) as _), cap);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "{name} did not finish in {} s; killed",
                    timeout.as_secs_f32()
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(format!("{name}: {e}")),
        }
    };
    Ok(Output {
        status,
        stdout: collect(&out, deadline),
        stderr: collect(&err, deadline),
    })
}

/// Read `r` on a thread of its own, chunk by chunk; past `cap` bytes it
/// keeps reading (the child is not left blocked on a full pipe) and
/// passes nothing on.
fn pipe(r: Option<Box<dyn Read + Send>>, cap: usize) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    if let Some(mut r) = r {
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            let mut sent = 0usize;
            while let Ok(n) = r.read(&mut buf) {
                let keep = cap.saturating_sub(sent).min(n);
                sent += keep;
                if n == 0 || keep > 0 && tx.send(buf[..keep].to_vec()).is_err() {
                    break;
                }
            }
        });
    }
    rx
}

/// Everything read until the pipe closes or `deadline` passes.
fn collect(rx: &mpsc::Receiver<Vec<u8>>, deadline: Instant) -> String {
    let mut b = Vec::new();
    while let Ok(chunk) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        b.extend_from_slice(&chunk);
    }
    String::from_utf8_lossy(&b).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str) -> Command {
        let mut c = Command::new("/bin/sh");
        c.arg("-c").arg(script);
        c
    }

    #[test]
    fn a_child_that_finishes_is_heard() {
        let o = output_within(
            &mut sh("echo out; echo err >&2; exit 3"),
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!((o.stdout.as_str(), o.stderr.as_str()), ("out\n", "err\n"));
        assert_eq!(o.status.code(), Some(3));
    }

    #[test]
    fn a_child_that_hangs_is_killed_at_its_deadline() {
        let t = Instant::now();
        let e = output_within(&mut sh("sleep 30"), Duration::from_millis(300))
            .err()
            .unwrap();
        assert!(e.contains("did not finish"), "{e}");
        assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    }

    #[test]
    fn a_grandchild_holding_the_pipe_does_not_hold_us() {
        let t = Instant::now();
        let o = output_within(&mut sh("echo hi; sleep 30 &"), Duration::from_millis(500)).unwrap();
        assert!(o.status.success());
        assert_eq!(
            o.stdout, "hi\n",
            "what it printed before the deadline is kept"
        );
        assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    }

    #[test]
    fn a_flood_is_cut_at_the_cap_and_the_child_still_finishes() {
        // 4 MB through a 1 KB cap: kept to the cap, and the child is
        // drained to the end rather than left blocked on a full pipe.
        let o = output_capped(
            &mut sh("head -c 4000000 /dev/zero | tr '\\0' x; echo done >&2"),
            Duration::from_secs(10),
            1024,
        )
        .unwrap();
        assert!(o.status.success());
        assert_eq!(o.stdout.len(), 1024);
        assert_eq!(o.stderr, "done\n");
    }
}
