//! Open in Kludge, or in the user's own editor (3.19.0): the escape hatch
//! from the note editor ("get things that require me to open a complete
//! editor", the user) and from a JSON detail ("an option to just open on
//! kl would help").
//!
//! A note goes to a 0600 file in a 0700 directory of its own
//! (`$TMPDIR/pluck-edit-<uid>`, under `PLUCK_HOME` for a scratch Pluck),
//! never anywhere else, and opens in a Ply pane: `kludge <file>` when
//! Kludge is installed (it edits a file and exits when its last session
//! closes), else `$VISUAL` / `$EDITOR` through the login shell (a
//! LaunchAgent has neither), else `open -W -t`. Without Ply it is `open -W
//! -t` (TextEdit). A watcher thread reads the file back each time it is
//! saved into the note (autosaved as an edit is), and ends when the
//! editor exits: the pane's command touches `<file>.done` then, `open -W`
//! returns. The file and its marker are deleted then, or after
//! `LONGEST`, or at the next start (`sweep`).
//!
//! A JSON detail's file holds the block as the view shows it with every
//! secret masked (`jsonview::Doc::block_text`); nothing is read back, and
//! it is deleted `GRACE` after Kludge started on it (Kludge has read it by
//! then), or at the next start. Note contents are never logged.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use crate::notes;

/// How often the watcher looks at the file.
const POLL: Duration = Duration::from_millis(400);
/// A session nobody closed (a pane killed, Pluck never told) ends here.
const LONGEST: Duration = Duration::from_secs(12 * 3600);
/// How long a JSON detail's file stays after Kludge started on it.
pub const GRACE: Duration = Duration::from_secs(30);

/// The directory the files go in: created 0700, refused when it is not a
/// plain directory of ours (a symlink, someone else's). A scratch Pluck
/// (`$PLUCK_HOME`, or `KLUG_SCRATCH=1` since 3.34.0) keeps them in its
/// data folder, so its start-up `sweep` never removes the files the
/// user's own Pluck has handed to an editor.
pub fn dir() -> Result<PathBuf, String> {
    let base = if crate::paths::home_overridden() || crate::paths::klug_scratch() {
        crate::paths::dir().ok_or("no Pluck directory")?.join("tmp")
    } else {
        std::env::temp_dir()
    };
    private_dir(&base.join(format!("pluck-edit-{}", uid())))
}

#[cfg(unix)]
fn uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

#[cfg(not(unix))]
fn uid() -> u32 {
    0
}

/// `d` as a private directory (made, or checked when it is there).
pub fn private_dir(d: &Path) -> Result<PathBuf, String> {
    if let Some(parent) = d.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut b = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    match b.create(d) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(format!("{}: {e}", d.display())),
    }
    let m = fs::symlink_metadata(d).map_err(|e| format!("{}: {e}", d.display()))?;
    if !m.file_type().is_dir() {
        return Err(format!("{} is not a directory", d.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if m.uid() != uid() {
            return Err(format!("{} is not ours", d.display()));
        }
        if m.mode() & 0o777 != 0o700 {
            fs::set_permissions(d, fs::Permissions::from_mode(0o700))
                .map_err(|e| format!("{}: {e}", d.display()))?;
        }
    }
    Ok(d.to_path_buf())
}

/// A new 0600 file `<stem>-<random>.<ext>` in `dir` holding `text`
/// (never an existing file or a symlink: `create_new`).
pub fn write_private(dir: &Path, stem: &str, ext: &str, text: &str) -> Result<PathBuf, String> {
    let tag: String = crate::crypto::random_bytes::<6>()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let path = dir.join(format!("{stem}-{tag}.{ext}"));
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    f.write_all(text.as_bytes())
        .and_then(|()| f.sync_all())
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// The marker the pane's command leaves when the editor exits.
pub fn done_marker(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".done");
    PathBuf::from(s)
}

/// Remove a file and its marker (quietly: either may be gone).
pub fn remove(path: &Path) {
    let _ = fs::remove_file(path);
    let _ = fs::remove_file(done_marker(path));
}

/// Daemon start: what an earlier run left (it stopped mid-edit) goes.
pub fn sweep() {
    let Ok(d) = dir() else {
        return;
    };
    let Ok(rd) = fs::read_dir(&d) else {
        return;
    };
    let mut n = 0;
    for e in rd.flatten() {
        if e.file_type().is_ok_and(|t| t.is_file()) && fs::remove_file(e.path()).is_ok() {
            n += 1;
        }
    }
    if n > 0 {
        say!("outside edits: removed {n} file(s) left from before");
    }
}

/// What opens the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Editor {
    /// `kludge <file>`.
    Kludge(PathBuf),
    /// `$VISUAL`, else `$EDITOR`, through the login shell; `open -W -t`
    /// when neither is set.
    Env,
}

impl Editor {
    /// What the footer and the hint call it.
    pub fn label(&self) -> &'static str {
        match self {
            Editor::Kludge(_) => "open in Kludge",
            Editor::Env => "open in my editor",
        }
    }
}

/// The login shell to find `$VISUAL` / `$EDITOR` in (a POSIX one: fish
/// would not read the script).
fn shell() -> String {
    std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty() && !s.ends_with("fish") && !s.ends_with("nu"))
        .unwrap_or_else(|| "/bin/zsh".into())
}

/// The argv a Ply pane runs for `file`: the editor, then the marker that
/// says it exited. No shell sees the path as code: it is `$1`.
pub fn pane_argv(editor: &Editor, file: &Path) -> Vec<String> {
    let f = file.to_string_lossy().into_owned();
    match editor {
        Editor::Kludge(bin) => vec![
            "/bin/sh".into(),
            "-c".into(),
            r#""$0" "$1"; : > "$1.done""#.into(),
            bin.to_string_lossy().into_owned(),
            f,
        ],
        Editor::Env => vec![
            shell(),
            "-lic".into(),
            concat!(
                r#"e="${VISUAL:-$EDITOR}"; "#,
                r#"if [ -n "$e" ]; then eval "$e \"\$1\""; else open -W -t "$1"; fi; "#,
                r#": > "$1.done""#
            )
            .into(),
            "pluck-edit".into(),
            f,
        ],
    }
}

/// Where a note's text goes when the file is saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Note(u64),
    /// A note not saved yet (it was blank): created on the first save
    /// with something in it, under this label.
    New(String),
}

/// What the file holds now, when it changed since `seen` (its modified
/// time and length). None: unchanged, gone, or not UTF-8.
fn changed(path: &Path, seen: &mut Option<(SystemTime, u64)>) -> Option<String> {
    let m = fs::metadata(path).ok()?;
    let now = (m.modified().ok()?, m.len());
    if *seen == Some(now) {
        return None;
    }
    *seen = Some(now);
    fs::read_to_string(path).ok()
}

/// What an editor saved, as the note's text: the one newline an editor
/// adds at the end is dropped when the note had none.
pub fn read_back(saved: &str, wrote: &str) -> String {
    match saved.strip_suffix('\n') {
        Some(s) if !wrote.ends_with('\n') => s.strip_suffix('\r').unwrap_or(s).to_string(),
        _ => saved.to_string(),
    }
}

/// Watch `path` on a thread until the editor exits (`<path>.done`, or
/// `exited` says so), putting each save into the note; then delete the
/// file. `wrote`: what the file started with. `wake`: repaint the panel.
pub fn watch(
    path: PathBuf,
    mut target: Target,
    wrote: String,
    exited: Option<Arc<std::sync::atomic::AtomicBool>>,
    wake: crate::sources::Waker,
) {
    std::thread::spawn(move || {
        let start = Instant::now();
        let mut seen = None;
        changed(&path, &mut seen);
        let mut last = wrote.clone();
        loop {
            std::thread::sleep(POLL);
            let done = done_marker(&path).exists()
                || exited
                    .as_ref()
                    .is_some_and(|e| e.load(std::sync::atomic::Ordering::Acquire))
                || start.elapsed() > LONGEST;
            if let Some(text) = changed(&path, &mut seen) {
                let text = read_back(&text, &wrote);
                if text != last {
                    last = text.clone();
                    if !apply(&mut target, &text) {
                        break;
                    }
                    wake();
                }
            }
            if done || !path.exists() {
                break;
            }
        }
        remove(&path);
        say!("outside edit: ended after {} s", start.elapsed().as_secs());
    });
}

/// Put `text` into the note; false when the note is gone (deleted
/// meanwhile: the session ends, nothing is written anywhere).
fn apply(target: &mut Target, text: &str) -> bool {
    match target {
        Target::Note(id) => {
            let Some(n) = notes::get(*id) else {
                say!("outside edit: note {id} is gone; stopped");
                return false;
            };
            notes::update(*id, &n.label, text);
            true
        }
        Target::New(label) => {
            if let Some(id) = notes::create(label, text) {
                *target = Target::Note(id);
            }
            true
        }
    }
}

/// Without Ply: `open -W -t <file>` (TextEdit), waited for on a thread;
/// the returned flag goes up when it returns.
pub fn open_text_edit(file: &Path) -> Result<Arc<std::sync::atomic::AtomicBool>, String> {
    if !cfg!(target_os = "macos") {
        return Err("no editor to open it in (Ply or macOS's open)".into());
    }
    let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let opener = std::path::Path::new("/usr/bin/open");
    let mut child = std::process::Command::new(crate::command::guarded(opener, &[file]).as_ref())
        .args(["-W", "-t"])
        .arg(file)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("open -t: {e}"))?;
    let up = flag.clone();
    std::thread::spawn(move || {
        let _ = child.wait();
        up.store(true, std::sync::atomic::Ordering::Release);
    });
    Ok(flag)
}

/// Delete `path` `GRACE` from now, on a thread (a JSON detail's file once
/// Kludge has read it).
pub fn remove_later(path: PathBuf) {
    std::thread::spawn(move || {
        std::thread::sleep(GRACE);
        remove(&path);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_private_new_and_never_follow_a_link() {
        let base = crate::paths::test_dir("outside-private");
        let d = private_dir(&base.join("edit")).unwrap();
        let f = write_private(&d, "note", "txt", "hello").unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "hello");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&d), 0o700);
            assert_eq!(mode(&f), 0o600);
            // A directory made too open is closed again.
            fs::set_permissions(&d, fs::Permissions::from_mode(0o755)).unwrap();
            private_dir(&d).unwrap();
            assert_eq!(mode(&d), 0o700);
            // A symlink in its place is refused.
            let link = base.join("link");
            std::os::unix::fs::symlink(&d, &link).unwrap();
            assert!(private_dir(&link).is_err());
        }
        let g = write_private(&d, "note", "txt", "x").unwrap();
        assert_ne!(f, g, "a new name each time");
        remove(&f);
        assert!(!f.exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn the_pane_runs_the_editor_with_the_path_as_an_argument() {
        let f = Path::new("/tmp/pluck-edit-501/note-ab.txt");
        let a = pane_argv(&Editor::Kludge("/u/bin/kludge".into()), f);
        assert_eq!(
            a,
            [
                "/bin/sh",
                "-c",
                r#""$0" "$1"; : > "$1.done""#,
                "/u/bin/kludge",
                "/tmp/pluck-edit-501/note-ab.txt"
            ]
        );
        let e = pane_argv(&Editor::Env, f);
        assert_eq!(e[1], "-lic");
        assert!(e[2].contains("${VISUAL:-$EDITOR}") && e[2].contains("open -W -t"));
        assert_eq!(&e[3..], ["pluck-edit", "/tmp/pluck-edit-501/note-ab.txt"]);
        assert_eq!(
            done_marker(f),
            Path::new("/tmp/pluck-edit-501/note-ab.txt.done")
        );
        assert_eq!(Editor::Env.label(), "open in my editor");
    }

    #[test]
    fn an_editors_final_newline_is_dropped_only_when_the_note_had_none() {
        assert_eq!(read_back("abc\n", "abc"), "abc");
        assert_eq!(read_back("abc\r\n", "abc"), "abc");
        assert_eq!(read_back("abc\n", "abc\n"), "abc\n");
        assert_eq!(read_back("abc\n\n", "abc"), "abc\n");
        assert_eq!(read_back("abc", "x"), "abc");
    }

    #[test]
    fn changed_sees_a_save_once() {
        let d = crate::paths::test_dir("outside-changed");
        let f = d.join("n.txt");
        fs::write(&f, "one").unwrap();
        let mut seen = None;
        assert_eq!(changed(&f, &mut seen).as_deref(), Some("one"));
        assert_eq!(changed(&f, &mut seen), None, "unchanged");
        fs::write(&f, "two!").unwrap();
        assert_eq!(changed(&f, &mut seen).as_deref(), Some("two!"));
        fs::remove_file(&f).unwrap();
        assert_eq!(changed(&f, &mut seen), None, "gone");
        let _ = fs::remove_dir_all(&d);
    }
}
