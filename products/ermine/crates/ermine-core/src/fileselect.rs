//! `fileselect.handler = external`: the command that picks files for an `<input
//! type=file>` (or a folder for `prompt-fileselect-external`), as qutebrowser's
//! `shared.choose_file` runs it. Pure: the shell starts the process and reads the file.

/// What the page (or the prompt) asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    SingleFile,
    MultipleFiles,
    Folder,
}

impl Mode {
    /// The setting with the command for this mode.
    pub fn setting(self) -> &'static str {
        match self {
            Mode::SingleFile => "fileselect.single_file.command",
            Mode::MultipleFiles => "fileselect.multiple_files.command",
            Mode::Folder => "fileselect.folder.command",
        }
    }
}

/// The argv to run: `{}` in any argument becomes `tmpfile`, which the picker writes the
/// choice to; without a `{}` anywhere the choice is read from its standard output
/// (`true`). A leading `~/` in the program is expanded with `home`.
pub fn argv(command: &[String], tmpfile: &str, home: &str) -> (Vec<String>, bool) {
    let stdout = !command.iter().any(|a| a.contains("{}"));
    let argv = command
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let a = a.replace("{}", tmpfile);
            match a.strip_prefix("~/") {
                Some(rest) if i == 0 => format!("{home}/{rest}"),
                _ => a,
            }
        })
        .collect();
    (argv, stdout)
}

/// The paths the picker wrote, one per line, for `mode`: `Err` with qutebrowser's message
/// when a single-file or folder picker returned several. `exists(path, want_dir)` says
/// whether a path is there (and is a folder when `want_dir`); paths that are not are
/// dropped with a message each.
pub fn selection(
    text: &str,
    mode: Mode,
    exists: impl Fn(&str, bool) -> bool,
) -> (Vec<String>, Vec<String>) {
    let mut paths: Vec<String> = text
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect();
    let mut errors = Vec::new();
    if mode != Mode::MultipleFiles && paths.len() > 1 {
        errors.push(format!(
            "More than one {} chosen, using only the first",
            if mode == Mode::Folder {
                "folder"
            } else {
                "file"
            }
        ));
        paths.truncate(1);
    }
    paths.retain(|p| {
        let ok = exists(p, mode == Mode::Folder);
        if !ok {
            errors.push(format!(
                "Ignoring non-existent {}: {p}",
                if mode == Mode::Folder {
                    "folder"
                } else {
                    "file"
                }
            ));
        }
        ok
    });
    (paths, errors)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn placeholder_or_stdout() {
        let (argv, stdout) = argv(
            &s(&["xterm", "-e", "ranger", "--choosefile={}"]),
            "/tmp/f",
            "/h",
        );
        assert_eq!(argv, s(&["xterm", "-e", "ranger", "--choosefile=/tmp/f"]));
        assert!(!stdout);
        let (argv, stdout) = super::argv(&s(&["~/bin/pick", "--dir", "~/x"]), "/tmp/f", "/h");
        assert_eq!(argv, s(&["/h/bin/pick", "--dir", "~/x"]));
        assert!(stdout);
    }

    #[test]
    fn selections() {
        let all = |_: &str, _: bool| true;
        assert_eq!(
            selection("/a\n/b\n\n", Mode::MultipleFiles, all),
            (s(&["/a", "/b"]), vec![])
        );
        let (paths, errors) = selection("/a\n/b\n", Mode::SingleFile, all);
        assert_eq!(paths, s(&["/a"]));
        assert_eq!(
            errors,
            s(&["More than one file chosen, using only the first"])
        );
        let only_dirs = |p: &str, dir: bool| dir && p == "/d";
        assert_eq!(
            selection("/d\n", Mode::Folder, only_dirs),
            (s(&["/d"]), vec![])
        );
        assert_eq!(
            selection("/f\n", Mode::Folder, only_dirs),
            (vec![], s(&["Ignoring non-existent folder: /f"]))
        );
        assert_eq!(selection("", Mode::SingleFile, all), (vec![], vec![]));
    }
}
