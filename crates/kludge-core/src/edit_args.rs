//! `kludge <file>[:line[:col]] ...` (and `kl <file>`): which command
//! lines are file targets for an edit session, the pure half of `main`'s
//! dispatch. The filesystem is asked through a closure so the tests need
//! nothing but a temp dir.

use std::path::{Path, PathBuf};

use kludge_ipc::OpenFileTarget;

/// What a command line asks for, before the subcommand dispatch.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Invocation {
    /// No arguments, a subcommand or a flag: `main`'s dispatch decides.
    Dispatch,
    /// `kl <tab>`: a new session on that tab (a `[ui] tabs` key).
    Tab(&'static str),
    /// `kludge <file>[:line[:col]] ...`: an edit session on these files,
    /// absolute (resolved against the invoking process's cwd).
    Edit(Vec<OpenFileTarget>),
}

/// What is at a path, for [`parse_invocation`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PathKind {
    File,
    Dir,
}

/// [`parse_invocation`]'s view of the real filesystem.
pub(crate) fn disk_kind(p: &Path) -> Option<PathKind> {
    let meta = std::fs::metadata(p).ok()?;
    Some(if meta.is_dir() {
        PathKind::Dir
    } else {
        PathKind::File
    })
}

/// The subcommands `main` dispatches itself, built in this build or not (a
/// slim build's `http` still answers with its error). `env` is the
/// hidden pre-v3.11 name of `profile`, `__complete` the hidden completer;
/// shell completion offers the rest (`completions::top_words`).
pub(crate) const DISPATCH_WORDS: &[&str] = &[
    "kg",
    "slm",
    "http",
    "notes",
    "cloud",
    "config",
    "profile",
    "db",
    "debug",
    "server",
    "init",
    "models",
    "fetch-models",
    "migrate-sled",
    "completions",
    "env",
    "__complete",
];

/// The first words `main` dispatches itself: every subcommand
/// ([`DISPATCH_WORDS`], the migrator's) and every flag (`-...`).
fn is_dispatch_word(word: &str) -> bool {
    word.starts_with('-')
        || crate::migrate::is_migrate_command(word)
        || DISPATCH_WORDS.contains(&word)
}

/// Read a command line. `args` are the arguments after `argv[0]`, `kl`
/// whether the binary runs as `kl`, `cwd` the invoking process's
/// directory, `kind` what is at a path.
///
/// - Under `kl`, one argument that names a tab is that tab - unless a
///   file of that exact name is in `cwd`: then the file is edited.
/// - A first word that is a subcommand or a flag is `Dispatch`.
/// - Otherwise every argument is a file target: an existing file, or a
///   path that looks like one (a `/` or a `.` in it) whose directory
///   exists (a new file). `path:LINE` / `path:LINE:COL` (grep / vim style)
///   and a `+LINE` before a path set the position; `--` ends the flags.
///   Anything else is the unknown-argument error, a directory says so.
pub(crate) fn parse_invocation(
    args: &[String],
    kl: bool,
    cwd: &Path,
    kind: &dyn Fn(&Path) -> Option<PathKind>,
) -> Result<Invocation, String> {
    let Some(first) = args.first() else {
        return Ok(Invocation::Dispatch);
    };
    if kl
        && let [one] = args
        && let Some(tab) = kludge_tab_api::tab_for_arg(one)
    {
        // `kl e` with a file called `e` here edits the file.
        let here = absolute(cwd, one);
        if kind(&here) == Some(PathKind::File) {
            return Ok(Invocation::Edit(vec![OpenFileTarget {
                path: here,
                line: None,
                col: None,
            }]));
        }
        return Ok(Invocation::Tab(tab));
    }
    let rest = match first.as_str() {
        "--" => &args[1..],
        word if is_dispatch_word(word) => return Ok(Invocation::Dispatch),
        _ => args,
    };
    let mut targets = Vec::new();
    let mut line_next: Option<u32> = None;
    for arg in rest {
        if let Some(n) = arg.strip_prefix('+')
            && let Ok(n) = n.parse::<u32>()
        {
            line_next = Some(n);
            continue;
        }
        let mut t = target(arg, cwd, kind).ok_or_else(|| unknown(arg, kl))??;
        if let Some(n) = line_next.take() {
            t.line = Some(n);
            t.col = None;
        }
        targets.push(t);
    }
    if line_next.is_some() {
        return Err("a +LINE needs a file after it".into());
    }
    if targets.is_empty() {
        return Err("-- needs a file after it".into());
    }
    Ok(Invocation::Edit(targets))
}

/// One argument as a target: `None` when it is no plausible path,
/// `Some(Err)` for a directory.
fn target(
    arg: &str,
    cwd: &Path,
    kind: &dyn Fn(&Path) -> Option<PathKind>,
) -> Option<Result<OpenFileTarget, String>> {
    let whole = absolute(cwd, arg);
    let at = |path: PathBuf, line, col| Some(Ok(OpenFileTarget { path, line, col }));
    match kind(&whole) {
        Some(PathKind::File) => return at(whole, None, None),
        Some(PathKind::Dir) => {
            return Some(Err(format!(
                "{arg} is a directory - kludge <file> edits files"
            )));
        }
        None => {}
    }
    let (base, line, col) = split_position(arg);
    let path = absolute(cwd, base);
    if line.is_some() && kind(&path) == Some(PathKind::File) {
        return at(path, line, col);
    }
    // A new file: it must read as a path, so a mistyped subcommand
    // (`kludge serve`) stays an error instead of an empty buffer.
    let looks = base.contains('/') || base.contains('.');
    let parent_dir = path
        .parent()
        .is_some_and(|d| kind(d) == Some(PathKind::Dir));
    (looks && parent_dir && kind(&path).is_none()).then_some(Ok(OpenFileTarget { path, line, col }))
}

/// `a.rs:12:3` -> `("a.rs", 12, 3)`, `a.rs:12` -> `("a.rs", 12, None)`;
/// anything else is the whole text with no position.
fn split_position(arg: &str) -> (&str, Option<u32>, Option<u32>) {
    let num = |s: &str| {
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse().ok())
            .flatten()
    };
    if let Some((head, last)) = arg.rsplit_once(':')
        && let Some(last) = num(last)
    {
        if let Some((base, mid)) = head.rsplit_once(':')
            && let Some(mid) = num(mid)
            && !base.is_empty()
        {
            return (base, Some(mid), Some(last));
        }
        if !head.is_empty() {
            return (head, Some(last), None);
        }
    }
    (arg, None, None)
}

/// `arg` against `cwd` when relative, `.` components dropped.
fn absolute(cwd: &Path, arg: &str) -> PathBuf {
    cwd.join(arg).components().collect()
}

fn unknown(arg: &str, kl: bool) -> String {
    crate::unknown_arg_message(arg, kl)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    /// A temp cwd with `src/main.rs`, `notes.md` and a `src` directory.
    struct Cwd(PathBuf);

    impl Drop for Cwd {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn cwd(name: &str) -> Cwd {
        let dir =
            std::env::temp_dir().join(format!("kludge-edit-args-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(dir.join("notes.md"), "# n\n").unwrap();
        Cwd(dir)
    }

    fn parse(line: &str, kl: bool, cwd: &Path) -> Result<Invocation, String> {
        parse_invocation(&args(line), kl, cwd, &disk_kind)
    }

    fn edit(path: PathBuf, line: Option<u32>, col: Option<u32>) -> OpenFileTarget {
        OpenFileTarget { path, line, col }
    }

    /// `kludge src/main.rs:12:3`, `:12`, `+5 file`, several files, an
    /// absolute path and a new file are edit targets, made absolute.
    #[test]
    fn files_with_positions_are_edit_targets() {
        let c = cwd("pos");
        let d = &c.0;
        let main = d.join("src/main.rs");
        assert_eq!(
            parse("src/main.rs:12:3", false, d),
            Ok(Invocation::Edit(vec![edit(
                main.clone(),
                Some(12),
                Some(3)
            )]))
        );
        assert_eq!(
            parse("./src/main.rs:12 notes.md", false, d),
            Ok(Invocation::Edit(vec![
                edit(main.clone(), Some(12), None),
                edit(d.join("notes.md"), None, None),
            ]))
        );
        assert_eq!(
            parse("+5 src/main.rs", true, d),
            Ok(Invocation::Edit(vec![edit(main.clone(), Some(5), None)]))
        );
        let abs = main.display().to_string();
        assert_eq!(
            parse(&abs, false, Path::new("/")),
            Ok(Invocation::Edit(vec![edit(main.clone(), None, None)]))
        );
        assert_eq!(
            parse("src/new.rs", false, d),
            Ok(Invocation::Edit(vec![edit(
                d.join("src/new.rs"),
                None,
                None
            )])),
            "a new file in an existing directory"
        );
        assert_eq!(
            parse("-- notes.md", false, d),
            Ok(Invocation::Edit(vec![edit(d.join("notes.md"), None, None)]))
        );
    }

    /// `kl notes` is the Notes tab, unless a file called `notes` is here;
    /// `kludge notes` stays the subcommand either way.
    #[test]
    fn kl_tab_wins_unless_a_file_of_that_name_is_here() {
        let c = cwd("kl");
        let d = &c.0;
        assert_eq!(parse("notes", true, d), Ok(Invocation::Tab("notes")));
        assert_eq!(parse("e", true, d), Ok(Invocation::Tab("editor")));
        std::fs::write(d.join("notes"), "todo\n").unwrap();
        assert_eq!(
            parse("notes", true, d),
            Ok(Invocation::Edit(vec![edit(d.join("notes"), None, None)]))
        );
        assert_eq!(
            parse("notes", false, d),
            Ok(Invocation::Dispatch),
            "kludge notes: the subcommand"
        );
        assert_eq!(parse("e", true, d), Ok(Invocation::Tab("editor")));
    }

    /// Quick access: `kl http` (one word) is the tab; `kl http ls` (two or
    /// more) is the subcommand, with or without flags.
    #[test]
    fn kl_http_is_the_tab_and_kl_http_ls_the_subcommand() {
        let c = cwd("quick");
        let d = &c.0;
        assert_eq!(parse("http", true, d), Ok(Invocation::Tab("http")));
        for line in [
            "http ls",
            "http ls api/users",
            "http send api/users/list --fail",
            "http token api/x --json",
            "http history -n 5",
        ] {
            assert_eq!(parse(line, true, d), Ok(Invocation::Dispatch), "kl {line}");
            assert_eq!(
                parse(line, false, d),
                Ok(Invocation::Dispatch),
                "kludge {line}"
            );
        }
    }

    /// `kl kg show x` is the subcommand (not a file `kg`), and so are the
    /// completion words, under either name.
    #[test]
    fn kl_kg_show_and_the_completion_words_are_subcommands() {
        let c = cwd("quick-kg");
        let d = &c.0;
        for line in [
            "kg show x",
            "kg show api:users.py#load_user --notes",
            "completions zsh",
            "__complete http send a",
            "__complete",
        ] {
            assert_eq!(parse(line, true, d), Ok(Invocation::Dispatch), "kl {line}");
            assert_eq!(
                parse(line, false, d),
                Ok(Invocation::Dispatch),
                "kludge {line}"
            );
        }
    }

    /// The same split for the cloud verbs: `kl cloud` is the tab, `kl
    /// cloud s3 ls` the subcommand.
    #[test]
    fn kl_cloud_is_the_tab_and_kl_cloud_s3_ls_the_subcommand() {
        let c = cwd("quick-cloud");
        let d = &c.0;
        assert_eq!(parse("cloud", true, d), Ok(Invocation::Tab("cloud")));
        for line in [
            "cloud s3 ls",
            "cloud s3 get logs/readme.txt -o r.txt",
            "cloud ddb scan users -n 2 --json",
            "cloud valkey keys user:* --conn cache1",
            "cloud vault ls ap000001/plat",
        ] {
            assert_eq!(parse(line, true, d), Ok(Invocation::Dispatch), "kl {line}");
            assert_eq!(
                parse(line, false, d),
                Ok(Invocation::Dispatch),
                "kludge {line}"
            );
        }
    }

    /// Flags and subcommands go to the dispatch; `--tab e` is unchanged.
    #[test]
    fn flags_and_subcommands_are_dispatched() {
        let c = cwd("flags");
        let d = &c.0;
        for line in [
            "",
            "--tab e",
            "-t http",
            "--list",
            "server status",
            "kg search x",
            "config edit",
            "--bogus",
        ] {
            assert_eq!(parse(line, false, d), Ok(Invocation::Dispatch), "{line:?}");
        }
        assert_eq!(parse("--tab e", true, d), Ok(Invocation::Dispatch));
    }

    /// What is neither a tab, a flag, a subcommand nor a plausible path
    /// is still the unknown-argument error.
    #[test]
    fn an_unknown_argument_still_errors() {
        let c = cwd("unknown");
        let d = &c.0;
        let unknown = |a: &str, kl: bool| Err(crate::unknown_arg_message(a, kl));
        assert_eq!(
            parse("serve", false, d),
            unknown("serve", false),
            "a typo is no new file"
        );
        assert_eq!(parse("zz", true, d), unknown("zz", true));
        assert_eq!(
            parse("nodir/x.txt", false, d),
            unknown("nodir/x.txt", false)
        );
        assert_eq!(parse("notes.md serve", false, d), unknown("serve", false));
        assert_eq!(
            parse("src", false, d),
            Err("src is a directory - kludge <file> edits files".into())
        );
        assert_eq!(
            parse("notes.md +3", false, d),
            Err("a +LINE needs a file after it".into())
        );
    }

    #[test]
    fn split_position_reads_line_and_column() {
        assert_eq!(split_position("a.rs:12:3"), ("a.rs", Some(12), Some(3)));
        assert_eq!(split_position("a.rs:12"), ("a.rs", Some(12), None));
        assert_eq!(split_position("a.rs"), ("a.rs", None, None));
        assert_eq!(split_position("a.rs:x"), ("a.rs:x", None, None));
        assert_eq!(split_position(":12"), (":12", None, None));
        assert_eq!(split_position("a:b:12"), ("a:b", Some(12), None));
    }
}
