//! External processes: `:spawn`, userscripts (qutebrowser's FIFO protocol) and the external
//! editor. Everything blocking runs on its own thread; results come back to the shell as
//! `UserEvent::Call` closures, so the main thread never waits on a process or a file.

use crate::shell::{Shell, call_on_main};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How `:spawn` reports on a process.
#[derive(Clone, Copy, Default)]
pub struct Report {
    /// Messages when the process starts and exits.
    pub verbose: bool,
    /// Every stdout line as an info message, every stderr line as an error.
    pub output_messages: bool,
    /// Show stdout+stderr in a new tab when the process exits.
    pub output: bool,
}

pub struct Spec {
    pub what: &'static str,
    pub cmd: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub report: Report,
    /// Runs on the main thread after the process exits, with the exit code (None if killed).
    pub on_exit: Option<Box<dyn FnOnce(&mut Shell, Option<i32>) + Send>>,
}

pub fn expand_user(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("~/") {
        return format!("{}/{rest}", std::env::var("HOME").unwrap_or_default());
    }
    if path == "~" {
        return std::env::var("HOME").unwrap_or_default();
    }
    path.to_string()
}

/// Start a process detached from Ermine (its own session; keeps running after quit).
pub fn start_detached(cmd: &str, args: &[String]) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    let mut c = Command::new(cmd);
    c.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    c.spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Start `spec.cmd` and watch it from a thread. Fails synchronously only if the process
/// cannot be started.
pub fn start(spec: Spec) -> Result<u32, String> {
    let Spec {
        what,
        cmd,
        args,
        env,
        report,
        on_exit,
    } = spec;
    let mut c = Command::new(&cmd);
    c.args(&args)
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c
        .spawn()
        .map_err(|e| format!("Error while spawning {what}: {e}"))?;
    let pid = child.id();
    let cmdline = std::iter::once(cmd.clone())
        .chain(args.iter().cloned())
        .collect::<Vec<_>>()
        .join(" ");
    tracing::debug!(pid, "executing {what}: {cmdline}");
    if report.verbose {
        let line = cmdline.clone();
        call_on_main(move |s| s.show_info(format!("Executing: {line}")));
    }
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let out_buf: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
    let err_buf: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
    let readers = [
        (
            Box::new(stdout) as Box<dyn std::io::Read + Send>,
            out_buf.clone(),
            false,
        ),
        (
            Box::new(stderr) as Box<dyn std::io::Read + Send>,
            err_buf.clone(),
            true,
        ),
    ]
    .into_iter()
    .map(|(reader, buf, is_err)| {
        std::thread::spawn(move || {
            for line in BufReader::new(reader).lines().map_while(Result::ok) {
                buf.lock().unwrap().push_str(&line);
                buf.lock().unwrap().push('\n');
                if report.output_messages {
                    let text = line.clone();
                    call_on_main(move |s| {
                        if is_err {
                            s.show_error(text)
                        } else {
                            s.show_info(text)
                        }
                    });
                }
            }
        })
    })
    .collect::<Vec<_>>();
    std::thread::Builder::new()
        .name(format!("{what}-{pid}"))
        .spawn(move || {
            let status = child.wait();
            for r in readers {
                let _ = r.join();
            }
            let code = status.ok().and_then(|s| s.code());
            let stdout = std::mem::take(&mut *out_buf.lock().unwrap());
            let stderr = std::mem::take(&mut *err_buf.lock().unwrap());
            tracing::debug!(pid, ?code, "{what} exited");
            call_on_main(move |s| {
                match code {
                    Some(0) => {
                        if report.verbose {
                            s.show_info(format!("{} exited successfully.", capitalize(what)));
                        }
                    }
                    Some(c) => {
                        s.show_error(format!("{} exited with status {c}.", capitalize(what)));
                        if !stderr.trim().is_empty() && !report.output_messages {
                            tracing::warn!("{what} stderr:\n{}", stderr.trim_end());
                        }
                    }
                    None => s.show_error(format!("{} was killed.", capitalize(what))),
                }
                if report.output {
                    s.show_output_page(&cmdline, &stdout, &stderr);
                }
                if let Some(f) = on_exit {
                    f(s, code);
                }
            });
        })
        .map_err(|e| e.to_string())?;
    Ok(pid)
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

// --- userscripts ---------------------------------------------------------------------------

/// Where `:spawn --userscript name` looks for `name`: Ermine's own directory first, then
/// qutebrowser's, so an existing collection keeps working.
pub fn userscript_dirs() -> Vec<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let mut dirs = vec![crate::ermine_dir().join("userscripts")];
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        dirs.push(PathBuf::from(xdg).join("qutebrowser").join("userscripts"));
    } else {
        dirs.push(
            home.join(".local")
                .join("share")
                .join("qutebrowser")
                .join("userscripts"),
        );
    }
    dirs.push(PathBuf::from("/usr/share/qutebrowser/userscripts"));
    dirs
}

/// Resolve a userscript name or path (`~` expanded).
pub fn find_userscript(cmd: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(expand_user(cmd));
    if path.is_absolute() {
        if path.exists() {
            return Ok(path);
        }
        return Err(format!("Userscript '{}' not found", path.display()));
    }
    let dirs = userscript_dirs();
    for dir in &dirs {
        let candidate = dir.join(cmd);
        if candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(format!(
        "Userscript '{cmd}' not found in userscript directories {}",
        dirs.iter()
            .map(|d| d.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    ))
}

/// Directory for FIFOs (0700), like qutebrowser's runtime dir.
fn runtime_dir() -> Result<PathBuf, String> {
    use std::os::unix::fs::PermissionsExt;
    let dir = crate::ermine_dir().join("runtime");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Error creating {}: {e}", dir.display()))?;
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    Ok(dir)
}

fn unique_name(prefix: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    format!("{prefix}{}-{nanos}", std::process::id())
}

/// Line that the exit watcher writes into the FIFO so the reader thread stops: the reader
/// holds the FIFO open read/write (as qutebrowser does) and would otherwise never see EOF.
const FIFO_SENTINEL: &str = "\u{0}ermine-userscript-done";

/// Run a userscript with qutebrowser's protocol: `QUTE_FIFO` is a named pipe the script
/// writes command lines to, `QUTE_HTML`/`QUTE_TEXT` are files with the page source and text,
/// plus the `QUTE_*` variables in `env`.
pub fn run_userscript(
    path: &Path,
    args: Vec<String>,
    mut env: Vec<(String, String)>,
    html: String,
    text: String,
    report: Report,
) -> Result<(), String> {
    let dir = runtime_dir()?;
    let fifo = dir.join(unique_name("userscript-"));
    let c_path = std::ffi::CString::new(fifo.to_string_lossy().as_bytes()).unwrap();
    // SAFETY: a valid NUL-terminated path; mkfifo has no other preconditions.
    if unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) } != 0 {
        return Err(format!(
            "Error while creating FIFO: {}",
            std::io::Error::last_os_error()
        ));
    }
    let html_file = std::env::temp_dir().join(unique_name("ermine-userscript-html-"));
    let text_file = std::env::temp_dir().join(unique_name("ermine-userscript-text-"));
    std::fs::write(&html_file, html).map_err(|e| format!("Error writing QUTE_HTML: {e}"))?;
    std::fs::write(&text_file, text).map_err(|e| format!("Error writing QUTE_TEXT: {e}"))?;
    env.push(("QUTE_FIFO".into(), fifo.to_string_lossy().into_owned()));
    env.push(("QUTE_HTML".into(), html_file.to_string_lossy().into_owned()));
    env.push(("QUTE_TEXT".into(), text_file.to_string_lossy().into_owned()));

    // Reader: lines from the FIFO are command lines for the shell.
    let fifo_reader = fifo.clone();
    let reader = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&fifo_reader)
        .map_err(|e| format!("Error opening FIFO: {e}"))?;
    std::thread::Builder::new()
        .name("userscript-fifo".into())
        .spawn(move || {
            for line in BufReader::new(reader).lines().map_while(Result::ok) {
                if line == FIFO_SENTINEL {
                    break;
                }
                let line = line.trim().to_string();
                if line.is_empty() {
                    continue;
                }
                tracing::debug!("got userscript command: {line}");
                call_on_main(move |s| s.run_command_line(&line, None));
            }
        })
        .map_err(|e| e.to_string())?;

    let cleanup_fifo = fifo.clone();
    let on_exit: Box<dyn FnOnce(&mut Shell, Option<i32>) + Send> = Box::new(move |_s, _code| {
        // Stop the reader, then remove the pipe and the dump files.
        let fifo = cleanup_fifo;
        std::thread::spawn(move || {
            if let Ok(mut w) = std::fs::OpenOptions::new().write(true).open(&fifo) {
                let _ = writeln!(w, "{FIFO_SENTINEL}");
            }
            std::thread::sleep(Duration::from_millis(50));
            let _ = std::fs::remove_file(&fifo);
            let _ = std::fs::remove_file(&html_file);
            let _ = std::fs::remove_file(&text_file);
        });
    });
    start(Spec {
        what: "userscript",
        cmd: path.to_string_lossy().into_owned(),
        args,
        env,
        report,
        on_exit: Some(on_exit),
    })
    .map(|_| ())
    .map_err(|e| {
        let _ = std::fs::remove_file(&fifo);
        e
    })
}

// --- external editor -----------------------------------------------------------------------

/// Open `file` in `editor.command` and report its contents whenever it changes (saved while
/// the editor runs, or at exit). `on_update` runs on the main thread each time; `on_done`
/// after the editor exits, with whether it exited cleanly.
pub fn edit_file(
    command: Vec<String>,
    file: PathBuf,
    caret: Option<usize>,
    initial_text: &str,
    remove_file: bool,
    on_update: Arc<dyn Fn(&mut Shell, String) + Send + Sync>,
    on_done: Option<Box<dyn FnOnce(&mut Shell, bool) + Send>>,
) -> Result<(), String> {
    let (line, column) = line_column(initial_text, caret.unwrap_or(0));
    let Some((cmd, args)) = command.split_first() else {
        return Err("editor.command is empty".into());
    };
    let file_str = file.to_string_lossy().into_owned();
    let args: Vec<String> = args
        .iter()
        .map(|a| {
            a.replace("{file}", &file_str)
                .replace("{line}", &line.to_string())
                .replace("{line0}", &(line - 1).to_string())
                .replace("{column}", &column.to_string())
                .replace("{column0}", &(column - 1).to_string())
        })
        .collect();
    let cmd = expand_user(cmd);
    let mut child = Command::new(&cmd)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Error while spawning editor: {e}"))?;
    tracing::debug!(pid = child.id(), "editor: {cmd} {}", args.join(" "));
    let stderr = child.stderr.take();
    std::thread::Builder::new()
        .name("editor".into())
        .spawn(move || {
            let mut last_mtime = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
            let mut last_text: Option<String> = None;
            let report = |last_text: &mut Option<String>| match std::fs::read_to_string(&file) {
                Ok(text) => {
                    if last_text.as_deref() != Some(text.as_str()) {
                        *last_text = Some(text.clone());
                        let cb = on_update.clone();
                        call_on_main(move |s| cb(s, text));
                    }
                }
                Err(e) => {
                    let msg = format!("Failed to read back edited file: {e}");
                    call_on_main(move |s| s.show_error(msg));
                }
            };
            let status = loop {
                match child.try_wait() {
                    Ok(Some(status)) => break Some(status),
                    Ok(None) => {}
                    Err(_) => break None,
                }
                std::thread::sleep(Duration::from_millis(250));
                let mtime = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
                if mtime.is_some() && mtime != last_mtime {
                    last_mtime = mtime;
                    report(&mut last_text);
                }
            };
            let ok = matches!(status, Some(s) if s.success());
            if ok {
                report(&mut last_text);
            } else {
                let code = status.and_then(|s| s.code());
                let detail = stderr
                    .map(|mut e| {
                        let mut buf = String::new();
                        let _ = std::io::Read::read_to_string(&mut e, &mut buf);
                        buf
                    })
                    .unwrap_or_default();
                let msg = match code {
                    Some(c) => format!("Editor did quit abnormally (status {c})!"),
                    None => "Editor was killed!".to_string(),
                };
                if !detail.trim().is_empty() {
                    tracing::warn!("editor stderr: {}", detail.trim_end());
                }
                call_on_main(move |s| s.show_error(msg));
            }
            if remove_file {
                let _ = std::fs::remove_file(&file);
            }
            if let Some(done) = on_done {
                call_on_main(move |s| done(s, ok));
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Write `text` to a temporary file and edit it (`edit-text`, `edit-url`).
pub fn edit_text(
    command: Vec<String>,
    text: &str,
    caret: Option<usize>,
    remove_file: bool,
    on_update: Arc<dyn Fn(&mut Shell, String) + Send + Sync>,
    on_done: Option<Box<dyn FnOnce(&mut Shell, bool) + Send>>,
) -> Result<(), String> {
    let file = std::env::temp_dir().join(format!("{}.txt", unique_name("ermine-editor-")));
    std::fs::write(&file, text).map_err(|e| format!("Failed to create initial file: {e}"))?;
    edit_file(command, file, caret, text, remove_file, on_update, on_done)
}

/// 1-based line and column of a character offset (qutebrowser's `_calc_line_and_column`).
fn line_column(text: &str, caret: usize) -> (usize, usize) {
    let caret = caret.min(text.chars().count());
    let before: String = text.chars().take(caret).collect();
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, column)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_and_column() {
        assert_eq!(line_column("", 0), (1, 1));
        assert_eq!(line_column("abc", 2), (1, 3));
        assert_eq!(line_column("ab\ncd\nef", 4), (2, 2));
        assert_eq!(line_column("ab\n", 3), (2, 1));
        assert_eq!(line_column("ab", 10), (1, 3));
    }

    #[test]
    fn user_expansion() {
        let home = std::env::var("HOME").unwrap();
        assert_eq!(expand_user("~/x"), format!("{home}/x"));
        assert_eq!(expand_user("/abs"), "/abs");
    }
}
