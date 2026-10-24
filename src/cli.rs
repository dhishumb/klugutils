//! Command line: hand-rolled argument parsing (`parse`, pure) and the
//! client side of each subcommand (`run`), which talks to the daemon over
//! `ipc` and never touches the store files itself.

use std::fmt;
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::ipc::{self, Request, Response, WireItem, WireKind};

pub const USAGE: &str = "\
Usage:
  hoarder                       run the daemon (or, with data piped in, copy it)
  hoarder daemon                run the daemon: clipboard watcher, hotkeys, panel
  hoarder copy                  copy stdin as text
  hoarder copy --image          copy stdin as a PNG image
  hoarder copy FILE...          copy files (as file references, like Finder)
  hoarder copy --image FILE.png copy the image in FILE.png
  hoarder paste [-n N]          print item N (default 0, the newest): text as-is,
                                images as PNG bytes, files one path per line
        --image                 the newest image (or check that item N is one)
        --clipboard             put the item on the clipboard instead
  hoarder ls [-n N]             list items (index, kind, age, preview)
  hoarder rm N                  remove item N
  hoarder pin N                 pin or unpin item N
  hoarder clear                 remove every unpinned item
  hoarder show                  open the panel
  hoarder status                is the daemon running? pid, uptime, counts
  hoarder --version | --help

Kinds: ¶ text  ▣ image  ▤ files. Data lives in ~/.hoarder/ ($HOARDER_HOME).
Keybinds and settings: docs/USER_GUIDE.md.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Daemon,
    Copy(CopySource),
    Paste {
        index: Option<usize>,
        image: bool,
        clipboard: bool,
    },
    Ls {
        limit: Option<usize>,
    },
    Rm {
        index: usize,
    },
    Pin {
        index: usize,
    },
    Clear,
    Show,
    Status,
    Version,
    Help,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CopySource {
    StdinText,
    StdinImage,
    Files(Vec<PathBuf>),
    ImageFile(PathBuf),
}

/// A command line we can't run; `main` prints it with the usage text and
/// exits with status 2.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageError(pub String);

impl fmt::Display for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

pub const USAGE_EXIT: i32 = 2;

fn err<T>(msg: impl Into<String>) -> Result<T, UsageError> {
    Err(UsageError(msg.into()))
}

fn number(what: &str, s: Option<&String>) -> Result<usize, UsageError> {
    match s {
        None => err(format!("{what} needs a number")),
        Some(s) => s
            .parse()
            .map_err(|_| UsageError(format!("{what}: {s:?} is not a number"))),
    }
}

/// Parse the arguments after the program name. `stdin_is_data` decides
/// what a bare `hoarder` does: copy what is piped in (the xclip habit) or
/// run the daemon (launchd, Finder, a terminal). LaunchServices' `-psn_…`
/// argument is ignored.
pub fn parse(args: &[String], stdin_is_data: bool) -> Result<Command, UsageError> {
    let args: Vec<&String> = args.iter().filter(|a| !a.starts_with("-psn_")).collect();
    let Some((first, rest)) = args.split_first() else {
        return Ok(if stdin_is_data {
            Command::Copy(CopySource::StdinText)
        } else {
            Command::Daemon
        });
    };
    let no_args = |cmd: Command| -> Result<Command, UsageError> {
        match rest.first() {
            None => Ok(cmd),
            Some(a) => err(format!("{first}: unexpected argument {a:?}")),
        }
    };
    match first.as_str() {
        "--version" | "-V" => no_args(Command::Version),
        "--help" | "-h" | "help" => no_args(Command::Help),
        "daemon" => no_args(Command::Daemon),
        "clear" => no_args(Command::Clear),
        "show" => no_args(Command::Show),
        "status" => no_args(Command::Status),
        "copy" => {
            let mut image = false;
            let mut files = Vec::new();
            let mut flags_done = false;
            for a in rest {
                match a.as_str() {
                    "--" if !flags_done => flags_done = true,
                    "--image" | "-i" if !flags_done => image = true,
                    f if !flags_done && f.starts_with('-') && f != "-" => {
                        return err(format!("copy: unknown option {f:?}"));
                    }
                    _ => files.push(PathBuf::from(a.as_str())),
                }
            }
            Ok(Command::Copy(match (image, files.len()) {
                (false, 0) => CopySource::StdinText,
                (true, 0) => CopySource::StdinImage,
                (true, 1) => CopySource::ImageFile(files.remove(0)),
                (true, _) => return err("copy --image takes one file"),
                (false, _) => CopySource::Files(files),
            }))
        }
        "paste" => {
            let (mut index, mut image, mut clipboard) = (None, false, false);
            let mut it = rest.iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "-n" => index = Some(number("paste -n", it.next().copied())?),
                    "--image" | "-i" => image = true,
                    "--clipboard" | "-c" => clipboard = true,
                    other => return err(format!("paste: unknown argument {other:?}")),
                }
            }
            Ok(Command::Paste {
                index,
                image,
                clipboard,
            })
        }
        "ls" | "list" => {
            let mut limit = None;
            let mut it = rest.iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "-n" => limit = Some(number("ls -n", it.next().copied())?),
                    other => return err(format!("ls: unknown argument {other:?}")),
                }
            }
            Ok(Command::Ls { limit })
        }
        "rm" | "pin" => {
            if rest.len() != 1 {
                return err(format!("{first} takes exactly one item number"));
            }
            let index = number(first, rest.first().copied())?;
            Ok(if first.as_str() == "rm" {
                Command::Rm { index }
            } else {
                Command::Pin { index }
            })
        }
        other if other.starts_with('-') => err(format!("unknown option {other:?}")),
        other => err(format!("unknown command {other:?}")),
    }
}

/// True when stdin is a pipe or a regular file (not a terminal, not
/// /dev/null): `echo hi | hoarder` means copy.
#[cfg(unix)]
pub fn stdin_is_data() -> bool {
    use std::os::fd::AsFd;
    use std::os::unix::fs::FileTypeExt;
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return false;
    }
    let Ok(fd) = stdin.as_fd().try_clone_to_owned() else {
        return false;
    };
    std::fs::File::from(fd).metadata().is_ok_and(|m| {
        let ft = m.file_type();
        ft.is_fifo() || ft.is_file()
    })
}

#[cfg(not(unix))]
pub fn stdin_is_data() -> bool {
    false
}

/// Run a client command; returns the process exit status.
pub fn run(cmd: Command) -> i32 {
    let result = match cmd {
        Command::Version => {
            println!("hoarder {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Command::Help => {
            println!("{USAGE}");
            Ok(())
        }
        Command::Daemon => Err("internal: the daemon is not a client command".into()),
        Command::Copy(src) => copy(src),
        Command::Paste {
            index,
            image,
            clipboard,
        } => paste(index, image, clipboard),
        Command::Ls { limit } => ls(limit),
        Command::Rm { index } => expect_ok(Request::Remove { index }),
        Command::Pin { index } => match ipc::request(&Request::Pin { index }) {
            Ok(Response::Item(it)) => {
                println!(
                    "{} {}",
                    if it.pinned { "pinned" } else { "unpinned" },
                    it.index
                );
                Ok(())
            }
            other => Err(failure(other)),
        },
        Command::Clear => expect_ok(Request::Clear),
        Command::Show => expect_ok(Request::Show),
        Command::Status => status(),
    };
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("hoarder: {e}");
            1
        }
    }
}

/// The error text for anything but the expected response.
fn failure(r: Result<Response, String>) -> String {
    match r {
        Err(e) => e,
        Ok(Response::Error(e)) => e,
        Ok(other) => format!("unexpected response from the daemon: {other:?}"),
    }
}

fn expect_ok(req: Request) -> Result<(), String> {
    match ipc::request(&req) {
        Ok(Response::Ok) => Ok(()),
        other => Err(failure(other)),
    }
}

const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

fn read_stdin() -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    std::io::stdin()
        .read_to_end(&mut buf)
        .map_err(|e| format!("read stdin: {e}"))?;
    Ok(buf)
}

fn png_kind(png: Vec<u8>, from: &str) -> Result<WireKind, String> {
    if !png.starts_with(PNG_MAGIC) {
        return Err(format!("{from} is not a PNG image"));
    }
    Ok(WireKind::Image {
        w: 0,
        h: 0,
        len: png.len() as u64,
        png,
    })
}

fn copy(src: CopySource) -> Result<(), String> {
    let kind = match src {
        CopySource::StdinText => {
            let bytes = read_stdin()?;
            if bytes.is_empty() {
                return Err("nothing to copy (stdin was empty)".into());
            }
            let text = String::from_utf8(bytes).map_err(|_| {
                "stdin is not UTF-8 text (for a PNG use `hoarder copy --image`)".to_string()
            })?;
            WireKind::Text(text)
        }
        CopySource::StdinImage => png_kind(read_stdin()?, "stdin")?,
        CopySource::ImageFile(p) => {
            let bytes = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            png_kind(bytes, &p.display().to_string())?
        }
        CopySource::Files(files) => {
            let mut abs = Vec::with_capacity(files.len());
            for f in files {
                let a = std::path::absolute(&f).map_err(|e| format!("{}: {e}", f.display()))?;
                if std::fs::symlink_metadata(&a).is_err() {
                    return Err(format!("{}: no such file or directory", f.display()));
                }
                abs.push(a);
            }
            WireKind::Files(abs)
        }
    };
    match ipc::request(&Request::Copy { kind }) {
        Ok(Response::Item(_)) => Ok(()),
        other => Err(failure(other)),
    }
}

fn get(index: usize) -> Result<WireItem, String> {
    match ipc::request(&Request::Get { index }) {
        Ok(Response::Item(it)) => Ok(it),
        other => Err(failure(other)),
    }
}

fn list(limit: Option<usize>) -> Result<Vec<WireItem>, String> {
    match ipc::request(&Request::List { limit }) {
        Ok(Response::Items(items)) => Ok(items),
        other => Err(failure(other)),
    }
}

fn paste(index: Option<usize>, image: bool, clipboard: bool) -> Result<(), String> {
    let index = match (index, image) {
        (Some(i), _) => i,
        (None, false) => 0,
        (None, true) => list(None)?
            .iter()
            .find(|it| matches!(it.kind, WireKind::Image { .. }))
            .map(|it| it.index)
            .ok_or("no image items")?,
    };
    let item = get(index)?;
    if image && !matches!(item.kind, WireKind::Image { .. }) {
        return Err(format!("item {index} is not an image"));
    }
    if clipboard {
        // The daemon dedupes it (moving it to the front) and writes the
        // clipboard without recording it twice.
        return match ipc::request(&Request::Copy { kind: item.kind }) {
            Ok(Response::Item(_)) => Ok(()),
            other => Err(failure(other)),
        };
    }
    let mut out = std::io::stdout().lock();
    let write = match &item.kind {
        WireKind::Text(t) => out.write_all(t.as_bytes()),
        WireKind::Image { png, .. } => {
            if std::io::stdout().is_terminal() {
                return Err(
                    "refusing to write PNG bytes to a terminal; redirect it: hoarder paste > out.png"
                        .into(),
                );
            }
            out.write_all(png)
        }
        WireKind::Files(files) => files.iter().try_for_each(|f| {
            out.write_all(f.as_os_str().as_encoded_bytes())?;
            out.write_all(b"\n")
        }),
    };
    write
        .and_then(|()| out.flush())
        .map_err(|e| format!("write stdout: {e}"))
}

/// "12s", "5m", "3h", "4d".
pub fn age(captured_at: u64, now: u64) -> String {
    let s = now.saturating_sub(captured_at);
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    }
}

fn human_bytes(n: u64) -> String {
    match n {
        0..1024 => format!("{n} B"),
        1024..1_048_576 => format!("{} KB", n / 1024),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}

fn basename(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.to_string_lossy().into_owned())
}

pub fn glyph(kind: &WireKind) -> &'static str {
    match kind {
        WireKind::Text(_) => "¶",
        WireKind::Image { .. } => "▣",
        WireKind::Files(_) => "▤",
    }
}

const LS_PREVIEW_CHARS: usize = 72;

/// One `hoarder ls` line: `index  glyph  age  preview`.
pub fn ls_line(it: &WireItem, now: u64) -> String {
    let body = match &it.kind {
        WireKind::Text(t) => t
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect::<String>(),
        WireKind::Image { w, h, len, .. } => format!("{w}×{h} PNG, {}", human_bytes(*len)),
        WireKind::Files(f) => f.iter().map(|p| basename(p)).collect::<Vec<_>>().join(", "),
    };
    let mut preview = String::new();
    if it.pinned {
        preview.push_str("[pinned] ");
    }
    if let Some(l) = &it.label {
        preview.push_str(l);
        preview.push_str(": ");
    }
    preview.push_str(&body);
    if preview.chars().count() > LS_PREVIEW_CHARS {
        preview = preview.chars().take(LS_PREVIEW_CHARS - 1).collect();
        preview.push('…');
    }
    format!(
        "{:>3}  {}  {:>4}  {}",
        it.index,
        glyph(&it.kind),
        age(it.captured_at, now),
        preview
    )
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn ls(limit: Option<usize>) -> Result<(), String> {
    let now = unix_now();
    let mut out = std::io::stdout().lock();
    for it in list(limit)? {
        writeln!(out, "{}", ls_line(&it, now)).map_err(|e| format!("write stdout: {e}"))?;
    }
    Ok(())
}

fn status() -> Result<(), String> {
    match ipc::request(&Request::Status) {
        Ok(Response::Status {
            pid,
            uptime_s,
            items,
            pinned,
            secrets,
            hotkeys_ok,
            version,
        }) => {
            println!("running");
            println!("pid {pid}");
            println!("uptime {}", age(0, uptime_s));
            println!("items {items} ({pinned} pinned)");
            println!("secrets {secrets}");
            println!(
                "hotkeys {}",
                if hotkeys_ok { "ok" } else { "not registered" }
            );
            println!("version {version}");
            if let Some(p) = ipc::socket_path() {
                println!("socket {}", p.display());
            }
            Ok(())
        }
        other => Err(failure(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> Result<Command, UsageError> {
        let v: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        parse(&v, false)
    }

    #[test]
    fn copy_with_files_is_a_files_copy() {
        assert_eq!(
            p(&["copy", "a", "b"]),
            Ok(Command::Copy(CopySource::Files(vec![
                "a".into(),
                "b".into()
            ])))
        );
        assert_eq!(p(&["copy"]), Ok(Command::Copy(CopySource::StdinText)));
        assert_eq!(
            p(&["copy", "--image"]),
            Ok(Command::Copy(CopySource::StdinImage))
        );
        assert_eq!(
            p(&["copy", "--image", "x.png"]),
            Ok(Command::Copy(CopySource::ImageFile("x.png".into())))
        );
        assert_eq!(
            p(&["copy", "--", "--image"]),
            Ok(Command::Copy(CopySource::Files(vec!["--image".into()])))
        );
        assert!(p(&["copy", "--image", "a.png", "b.png"]).is_err());
    }

    #[test]
    fn paste_takes_an_index() {
        assert_eq!(
            p(&["paste", "-n", "3"]),
            Ok(Command::Paste {
                index: Some(3),
                image: false,
                clipboard: false
            })
        );
        assert_eq!(
            p(&["paste", "--image", "--clipboard"]),
            Ok(Command::Paste {
                index: None,
                image: true,
                clipboard: true
            })
        );
        assert!(p(&["paste", "-n"]).is_err());
        assert!(p(&["paste", "-n", "x"]).is_err());
    }

    #[test]
    fn unknown_flags_and_commands_are_usage_errors() {
        assert!(matches!(p(&["paste", "--bogus"]), Err(UsageError(_))));
        assert!(matches!(p(&["copy", "--bogus"]), Err(UsageError(_))));
        assert!(matches!(p(&["--bogus"]), Err(UsageError(_))));
        assert!(matches!(p(&["frobnicate"]), Err(UsageError(_))));
        assert!(matches!(p(&["status", "extra"]), Err(UsageError(_))));
        assert!(matches!(p(&["rm"]), Err(UsageError(_))));
        assert!(matches!(p(&["pin", "1", "2"]), Err(UsageError(_))));
        assert_eq!(USAGE_EXIT, 2);
    }

    #[test]
    fn bare_invocation_depends_on_stdin() {
        assert_eq!(parse(&[], false), Ok(Command::Daemon));
        assert_eq!(parse(&[], true), Ok(Command::Copy(CopySource::StdinText)));
        // LaunchServices' process serial number is not an argument.
        assert_eq!(
            parse(&["-psn_0_12345".to_string()], false),
            Ok(Command::Daemon)
        );
    }

    #[test]
    fn simple_commands_parse() {
        assert_eq!(p(&["daemon"]), Ok(Command::Daemon));
        assert_eq!(p(&["ls"]), Ok(Command::Ls { limit: None }));
        assert_eq!(p(&["ls", "-n", "5"]), Ok(Command::Ls { limit: Some(5) }));
        assert_eq!(p(&["rm", "2"]), Ok(Command::Rm { index: 2 }));
        assert_eq!(p(&["pin", "0"]), Ok(Command::Pin { index: 0 }));
        assert_eq!(p(&["clear"]), Ok(Command::Clear));
        assert_eq!(p(&["show"]), Ok(Command::Show));
        assert_eq!(p(&["status"]), Ok(Command::Status));
        assert_eq!(p(&["--version"]), Ok(Command::Version));
        assert_eq!(p(&["-h"]), Ok(Command::Help));
    }

    #[test]
    fn ls_lines_have_index_glyph_age_preview() {
        let it = WireItem {
            index: 3,
            id: 9,
            captured_at: 1000,
            label: None,
            slot: None,
            pinned: false,
            kind: WireKind::Text("hello\nworld".into()),
            truncated: false,
        };
        assert_eq!(ls_line(&it, 1125), "  3  ¶    2m  hello world");
        let files = WireItem {
            kind: WireKind::Files(vec!["/a/x.txt".into(), "/b/y".into()]),
            pinned: true,
            ..it.clone()
        };
        assert_eq!(ls_line(&files, 1000), "  3  ▤    0s  [pinned] x.txt, y");
        let img = WireItem {
            kind: WireKind::Image {
                w: 4,
                h: 2,
                len: 2048,
                png: Vec::new(),
            },
            ..it
        };
        assert_eq!(ls_line(&img, 1000 + 7200), "  3  ▣    2h  4×2 PNG, 2 KB");
    }

    #[test]
    fn age_buckets() {
        assert_eq!(age(10, 5), "0s");
        assert_eq!(age(0, 59), "59s");
        assert_eq!(age(0, 3599), "59m");
        assert_eq!(age(0, 86400 * 3), "3d");
    }
}
