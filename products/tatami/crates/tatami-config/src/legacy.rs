//! Paths in the config that point into tatami's folders from before
//! klugutils.
//!
//! `install.sh --migrate` moves `~/.config/tatami`, `~/.local/state/tatami`
//! and `~/.tatami` into `~/.klugutils/data/tatami` and removes them, so a
//! path the config names inside one of them (`[info] command =
//! "~/.config/tatami/sysinfo.sh"`, an `exec-and-forget` of a script kept
//! beside the config) names nothing afterwards. Two mends share one
//! matcher:
//!
//! - the migrate rewrites them in the moved `config.toml`
//!   ([`rewrite_file`], `tatami rewrite-old-paths`), keeping the original
//!   beside it;
//! - the daemon, about to run a command that names a missing path in an
//!   old folder whose counterpart in the new one exists, runs that
//!   ([`fallback`]) and says so once, so a config restored from a backup
//!   or copied from a machine that has not migrated still works.
//!
//! A reference is the old folder in a spelling a config uses (`~/…`,
//! `$HOME/…`, `${HOME}/…`, `$XDG_CONFIG_HOME/…`, `$XDG_STATE_HOME/…`, the
//! absolute path), not part of a longer name (`~/.config/tatami-old` is
//! not one). It is replaced in the same spelling, so a `~` the shell
//! expanded before still expands, and only the folder's part changes.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use klug_paths::{Env, Product};

/// One old folder in one spelling, and what replaces it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// As a config writes it: `~/.config/tatami`.
    pub old: String,
    /// The new folder in the same spelling: `~/.klugutils/data/tatami/config`.
    pub new: String,
    old_abs: PathBuf,
    new_abs: PathBuf,
}

/// One reference replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// 1-based line of the file (1 for a command).
    pub line: usize,
    /// The whole path as it was: `~/.config/tatami/sysinfo.sh`.
    pub old: String,
    /// And as it is now.
    pub new: String,
}

/// The spellings of each moved folder (`from` → `to`, both absolute),
/// longest first so `~/.tatami/run` wins over `~/.tatami`. A folder whose
/// new path would need quoting in TOML or the shell gets none.
pub fn rules(moves: &[(PathBuf, PathBuf)], env: &dyn Env) -> Vec<Rule> {
    let home = nonempty(env, "HOME");
    // The XDG variables as a config names them; unset, the spec's default.
    let xdg = |var: &str, default: &[&str]| {
        nonempty(env, var).or_else(|| {
            home.as_ref()
                .map(|h| default.iter().fold(h.clone(), |p, c| p.join(c)))
        })
    };
    let vars = [
        ("XDG_CONFIG_HOME", xdg("XDG_CONFIG_HOME", &[".config"])),
        (
            "XDG_STATE_HOME",
            xdg("XDG_STATE_HOME", &[".local", "state"]),
        ),
    ];
    let mut out: Vec<Rule> = Vec::new();
    for (from, to) in moves {
        let (Some(from_s), Some(to_s)) = (from.to_str(), to.to_str()) else {
            continue;
        };
        if to_s.contains(['"', '\'', '\\', '`', '$', '\n']) {
            continue;
        }
        let to_rel = home.as_deref().and_then(|h| rel(to, h));
        let under = |prefix: &str| match &to_rel {
            Some(r) => format!("{prefix}/{r}"),
            None => to_s.to_string(),
        };
        let mut spellings = vec![(from_s.to_string(), to_s.to_string())];
        if let Some(r) = home.as_deref().and_then(|h| rel(from, h)) {
            spellings.push((format!("~/{r}"), under("~")));
            spellings.push((format!("$HOME/{r}"), under("$HOME")));
            spellings.push((format!("${{HOME}}/{r}"), under("${HOME}")));
        }
        for (var, base) in &vars {
            if let Some(r) = base.as_deref().and_then(|b| rel(from, b)) {
                spellings.push((format!("${var}/{r}"), under("$HOME")));
                spellings.push((format!("${{{var}}}/{r}"), under("${HOME}")));
            }
        }
        for (old, new) in spellings {
            if !out.iter().any(|r| r.old == old) {
                out.push(Rule {
                    old,
                    new,
                    old_abs: from.clone(),
                    new_abs: to.clone(),
                });
            }
        }
    }
    out.sort_by_key(|r| std::cmp::Reverse(r.old.len()));
    out
}

/// The folders the daemon falls back from, once `data/tatami` exists:
/// each old folder (and the files `--migrate` moved one by one out of
/// `~/.tatami`) and where `--migrate` puts it. None before the move.
pub fn runtime_rules(env: &dyn Env) -> Vec<Rule> {
    let Some(new) = klug_paths::new_dir_in(env, Product::Tatami).filter(|d| d.is_dir()) else {
        return Vec::new();
    };
    let home = nonempty(env, "HOME");
    let mut moves = Vec::new();
    if let Some(x) = nonempty(env, "XDG_CONFIG_HOME") {
        moves.push((x.join("tatami"), new.join("config")));
    }
    if let Some(x) = nonempty(env, "XDG_STATE_HOME") {
        moves.push((x.join("tatami"), new.join("state")));
    }
    if let Some(h) = home {
        moves.push((h.join(".config").join("tatami"), new.join("config")));
        moves.push((h.join(".local/state/tatami"), new.join("state")));
        let t = h.join(".tatami");
        moves.push((
            t.join("config.toml"),
            new.join("config").join("config.toml"),
        ));
        moves.push((t.join("keymaps"), new.join("config").join("keymaps")));
        moves.push((t.join("run"), new.join("run")));
        moves.push((t, new.join("run")));
    }
    rules(&moves, env)
}

/// `cmd` with each reference whose old path is missing and whose new one
/// exists pointed at the new one; `None` when there is none.
pub fn fallback_with(
    cmd: &str,
    rules: &[Rule],
    exists: &dyn Fn(&Path) -> bool,
) -> Option<(String, Vec<Change>)> {
    let mut out = String::with_capacity(cmd.len() + 32);
    let mut changes = Vec::new();
    let mut at = 0;
    for r in find(cmd, rules) {
        let rule = &rules[r.rule];
        let tail = cmd[r.folder_end..r.end].trim_start_matches('/');
        let (old, new) = if tail.is_empty() {
            (rule.old_abs.clone(), rule.new_abs.clone())
        } else {
            (rule.old_abs.join(tail), rule.new_abs.join(tail))
        };
        if exists(&old) || !exists(&new) {
            continue;
        }
        out.push_str(&cmd[at..r.start]);
        out.push_str(&rule.new);
        at = r.folder_end;
        changes.push(Change {
            line: 1,
            old: cmd[r.start..r.end].to_string(),
            new: format!("{}{}", rule.new, &cmd[r.folder_end..r.end]),
        });
    }
    if changes.is_empty() {
        return None;
    }
    out.push_str(&cmd[at..]);
    Some((out, changes))
}

/// [`fallback_with`] against this process's environment and files, for
/// a command (or path) about to be used; each old path is logged once.
pub fn fallback(what: &str, cmd: &str) -> Option<String> {
    static LOGGED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    let rules = runtime_rules(&klug_paths::System);
    if rules.is_empty() {
        return None;
    }
    let (new, changes) = fallback_with(cmd, &rules, &|p| p.exists())?;
    let mut logged = LOGGED.lock().unwrap_or_else(|e| e.into_inner());
    for c in changes {
        if logged.insert(c.old.clone()) {
            tracing::warn!(
                "{what}: {} is gone (tatami's folders moved into ~/.klugutils); using {} — point the config at it",
                c.old,
                c.new
            );
        }
    }
    Some(new)
}

/// Every reference inside a TOML string in `text` replaced; comments and
/// everything outside strings are left alone.
pub fn rewrite_toml(text: &str, rules: &[Rule]) -> (String, Vec<Change>) {
    let mut out = String::with_capacity(text.len() + 64);
    let mut changes = Vec::new();
    let mut at = 0;
    for (s, e) in string_spans(text) {
        for r in find(&text[s..e], rules) {
            let (start, folder_end, end) = (s + r.start, s + r.folder_end, s + r.end);
            let rule = &rules[r.rule];
            out.push_str(&text[at..start]);
            out.push_str(&rule.new);
            at = folder_end;
            changes.push(Change {
                line: text[..start].matches('\n').count() + 1,
                old: text[start..end].to_string(),
                new: format!("{}{}", rule.new, &text[folder_end..end]),
            });
        }
    }
    out.push_str(&text[at..]);
    (out, changes)
}

/// `--migrate`'s rewrite: the references in `file` to the folders moved
/// (`from` → `to`) point at the new ones. With none, nothing is touched.
/// Otherwise the original is renamed to `backup` (which must not exist)
/// and the rewritten text takes its place with the same mode; a failure
/// on the way puts the original back. A config that is a link is left
/// alone (the link's target is someone else's file): the daemon's
/// fallback covers it.
pub fn rewrite_file(
    file: &Path,
    backup: &Path,
    moves: &[(PathBuf, PathBuf)],
    env: &dyn Env,
) -> Result<Rewrite, String> {
    let show = |p: &Path| p.display().to_string();
    let meta = fs::symlink_metadata(file).map_err(|e| format!("{}: {e}", show(file)))?;
    let text = fs::read_to_string(file).map_err(|e| format!("{}: {e}", show(file)))?;
    let (new, changes) = rewrite_toml(&text, &rules(moves, env));
    if changes.is_empty() {
        return Ok(Rewrite::Nothing);
    }
    if meta.file_type().is_symlink() {
        return Ok(Rewrite::Link(changes));
    }
    if toml::from_str::<toml::Table>(&text).is_ok() && toml::from_str::<toml::Table>(&new).is_err()
    {
        return Err(format!(
            "{}: the rewritten config does not parse",
            show(file)
        ));
    }
    if fs::symlink_metadata(backup).is_ok() {
        return Err(format!("{} exists already", show(backup)));
    }
    let name = file
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config.toml");
    let tmp = file.with_file_name(format!(".{name}.rewrite"));
    let _ = fs::remove_file(&tmp);
    let written = (|| {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(new.as_bytes())?;
        f.sync_all()?;
        fs::set_permissions(&tmp, meta.permissions())
    })();
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(format!("{}: {e}", show(&tmp)));
    }
    if let Err(e) = fs::rename(file, backup) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("{} → {}: {e}", show(file), show(backup)));
    }
    if let Err(e) = fs::rename(&tmp, file) {
        let _ = fs::rename(backup, file);
        let _ = fs::remove_file(&tmp);
        return Err(format!("{}: {e}", show(file)));
    }
    Ok(Rewrite::Done(changes))
}

/// What [`rewrite_file`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum Rewrite {
    /// No reference to a moved folder.
    Nothing,
    /// Rewritten; the original is the backup.
    Done(Vec<Change>),
    /// The config is a link: these were found and left as they are.
    Link(Vec<Change>),
}

// ---------------------------------------------------------------------------
// The matcher

struct Found {
    start: usize,
    /// Where the old folder's spelling ends (the rest of the path follows).
    folder_end: usize,
    /// Where the whole path ends.
    end: usize,
    rule: usize,
}

/// Each reference in `s`, left to right, never overlapping.
fn find(s: &str, rules: &[Rule]) -> Vec<Found> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if i == 0 || !continues_path(b[i - 1]) {
            let hit = rules.iter().position(|r| {
                b[i..].starts_with(r.old.as_bytes())
                    && b.get(i + r.old.len())
                        .is_none_or(|&c| c == b'/' || !in_name(c))
            });
            if let Some(rule) = hit {
                let folder_end = i + rules[rule].old.len();
                let mut end = folder_end;
                while end < b.len() && !ends_path(b[end]) {
                    end += 1;
                }
                out.push(Found {
                    start: i,
                    folder_end,
                    end,
                    rule,
                });
                i = end;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// A byte before a reference that makes it the tail of a longer path or
/// word (`/mnt/home/u/.config/tatami`, `x~/.tatami`).
fn continues_path(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"._-/~$}+@%".contains(&c) || c >= 0x80
}

/// A byte after the folder's name that makes it a longer name
/// (`tatami-old`, `tatami.bak`).
fn in_name(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"._-+@%~".contains(&c) || c >= 0x80
}

/// Where a path in a shell command or a TOML string stops.
fn ends_path(c: u8) -> bool {
    c.is_ascii_whitespace() || b"\"'`;|&()<>:,\\".contains(&c)
}

/// Byte ranges of the contents of every TOML string in `text` (basic,
/// literal and their multi-line forms), comments skipped. Lenient: an
/// unterminated one-line string ends at its line.
fn string_spans(text: &str) -> Vec<(usize, usize)> {
    let b = text.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'#' => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            q @ (b'"' | b'\'') => {
                let triple: &[u8] = if q == b'"' { b"\"\"\"" } else { b"'''" };
                let multi = b[i..].starts_with(triple);
                let start = i + if multi { 3 } else { 1 };
                let mut j = start;
                while j < b.len() {
                    let c = b[j];
                    if c == b'\\' && q == b'"' {
                        j += 2;
                        continue;
                    }
                    if (!multi && (c == q || c == b'\n')) || (multi && b[j..].starts_with(triple)) {
                        break;
                    }
                    j += 1;
                }
                let end = j.min(b.len());
                spans.push((start, end));
                i = end + if multi { 3 } else { 1 };
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    spans
}

fn nonempty(env: &dyn Env, var: &str) -> Option<PathBuf> {
    env.var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// `p` below `base`, as a relative UTF-8 path; `None` for `base` itself.
fn rel(p: &Path, base: &Path) -> Option<String> {
    let r = p.strip_prefix(base).ok()?.to_str()?;
    (!r.is_empty()).then(|| r.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use klug_paths::MapEnv;

    const HOME: &str = "/home/u";

    fn env() -> MapEnv {
        MapEnv::new().with_var("HOME", HOME)
    }

    /// What megabox's migrate moves: only ~/.config/tatami.
    fn megabox_rules() -> Vec<Rule> {
        let moves = [(
            PathBuf::from("/home/u/.config/tatami"),
            PathBuf::from("/home/u/.klugutils/data/tatami/config"),
        )];
        rules(&moves, &env())
    }

    #[test]
    fn megabox_info_line_keeps_its_comment_and_tilde() {
        let text = "[info]\ncommand = \"~/.config/tatami/sysinfo.sh\"   # alt+i: system stats on the sheet\n";
        let (new, changes) = rewrite_toml(text, &megabox_rules());
        assert_eq!(
            new,
            "[info]\ncommand = \"~/.klugutils/data/tatami/config/sysinfo.sh\"   # alt+i: system stats on the sheet\n"
        );
        assert_eq!(
            changes,
            vec![Change {
                line: 2,
                old: "~/.config/tatami/sysinfo.sh".into(),
                new: "~/.klugutils/data/tatami/config/sysinfo.sh".into(),
            }]
        );
    }

    #[test]
    fn every_spelling_is_rewritten_in_its_own_spelling() {
        let text = concat!(
            "[keys]\n",
            "\"alt+a\" = \"exec-and-forget $HOME/.config/tatami/a.sh --x\"\n",
            "\"alt+b\" = \"exec-and-forget ${HOME}/.config/tatami/b.sh\"\n",
            "\"alt+c\" = 'exec-and-forget /home/u/.config/tatami/c.sh'\n",
            "\"alt+d\" = \"exec-and-forget $XDG_CONFIG_HOME/tatami/d.sh\"\n",
            "\"alt+e\" = [\"exec-and-forget sh -c \\\"~/.config/tatami/e.sh; x\\\"\", \"normal\"]\n",
        );
        let (new, changes) = rewrite_toml(text, &megabox_rules());
        assert_eq!(changes.len(), 5, "{changes:?}");
        assert!(
            new.contains("$HOME/.klugutils/data/tatami/config/a.sh --x"),
            "{new}"
        );
        assert!(
            new.contains("${HOME}/.klugutils/data/tatami/config/b.sh"),
            "{new}"
        );
        assert!(
            new.contains("'exec-and-forget /home/u/.klugutils/data/tatami/config/c.sh'"),
            "{new}"
        );
        assert!(
            new.contains("$HOME/.klugutils/data/tatami/config/d.sh"),
            "{new}"
        );
        assert!(
            new.contains("\\\"~/.klugutils/data/tatami/config/e.sh; x\\\""),
            "{new}"
        );
        // Same lines, and it still parses.
        assert_eq!(new.lines().count(), text.lines().count());
        toml::from_str::<toml::Table>(&new).unwrap();
    }

    #[test]
    fn comments_longer_names_and_other_folders_are_left_alone() {
        let text = concat!(
            "# command = \"~/.config/tatami/sysinfo.sh\"\n",
            "a = \"~/.config/tatami-old/x.sh\"\n",
            "b = \"~/.config/tatami.bak\"\n",
            "c = \"/mnt/home/u/.config/tatami/x\"\n",
            "d = \"~/.local/bin/lock\"   # ~/.config/tatami/in-a-comment\n",
            "e = \"\"\"\n~/.config/tatami/multi.sh\n\"\"\"\n",
        );
        let (new, changes) = rewrite_toml(text, &megabox_rules());
        assert_eq!(changes.len(), 1, "{changes:?}");
        assert_eq!(changes[0].line, 7);
        assert_eq!(
            new,
            text.replace(
                "~/.config/tatami/multi.sh",
                "~/.klugutils/data/tatami/config/multi.sh"
            )
        );
    }

    #[test]
    fn the_folder_itself_and_the_longest_folder_win() {
        // ~/.tatami as 1.3 left it: config.toml to config/, run/ to run/,
        // anything else to run/<name>.
        let moves = [
            (
                PathBuf::from("/home/u/.tatami/run"),
                PathBuf::from("/k/data/tatami/run"),
            ),
            (
                PathBuf::from("/home/u/.tatami/config.toml"),
                PathBuf::from("/k/data/tatami/config/config.toml"),
            ),
            (
                PathBuf::from("/home/u/.tatami/stats.sh"),
                PathBuf::from("/k/data/tatami/run/stats.sh"),
            ),
        ];
        let text = "a = \"~/.tatami/stats.sh\"\nb = \"cat ~/.tatami/run/swap-status\"\nc = \"~/.tatami/config.toml\"\nd = \"~/.tatami/gone\"\n";
        let (new, changes) = rewrite_toml(text, &rules(&moves, &env()));
        // KLUG_HOME outside the home: absolute paths, whatever the spelling.
        assert_eq!(
            new,
            "a = \"/k/data/tatami/run/stats.sh\"\nb = \"cat /k/data/tatami/run/swap-status\"\nc = \"/k/data/tatami/config/config.toml\"\nd = \"~/.tatami/gone\"\n"
        );
        assert_eq!(changes.len(), 3);
    }

    #[test]
    fn rewrite_file_keeps_the_original_and_the_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("config.toml");
        let bak = dir.path().join("config.toml.pre-1.6.1");
        let text = "[info]\ncommand = \"~/.config/tatami/sysinfo.sh\"   # stats\n";
        fs::write(&cfg, text).unwrap();
        fs::set_permissions(&cfg, fs::Permissions::from_mode(0o640)).unwrap();
        let moves = [(
            PathBuf::from("/home/u/.config/tatami"),
            PathBuf::from("/home/u/.klugutils/data/tatami/config"),
        )];
        let Rewrite::Done(changes) = rewrite_file(&cfg, &bak, &moves, &env()).unwrap() else {
            panic!("not rewritten")
        };
        assert_eq!(changes.len(), 1);
        assert_eq!(fs::read_to_string(&bak).unwrap(), text);
        assert!(
            fs::read_to_string(&cfg)
                .unwrap()
                .contains("~/.klugutils/data/tatami/config/sysinfo.sh")
        );
        assert_eq!(
            fs::metadata(&cfg).unwrap().permissions().mode() & 0o777,
            0o640
        );
        // A second run finds nothing and touches nothing; a backup in the
        // way is refused before anything moves.
        assert_eq!(
            rewrite_file(&cfg, &bak, &moves, &env()).unwrap(),
            Rewrite::Nothing
        );
        fs::write(&cfg, text).unwrap();
        assert!(rewrite_file(&cfg, &bak, &moves, &env()).is_err());
        assert_eq!(fs::read_to_string(&cfg).unwrap(), text);
    }

    #[test]
    fn runtime_fallback_runs_the_moved_file_only_when_the_old_one_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let new = home.join(".klugutils/data/tatami");
        fs::create_dir_all(new.join("config")).unwrap();
        fs::write(new.join("config/sysinfo.sh"), "#!/bin/sh\n").unwrap();
        let env = MapEnv::new().with_var("HOME", &home);
        let rules = runtime_rules(&env);
        let exists = |p: &Path| p.exists();

        let cmd = "~/.config/tatami/sysinfo.sh --short";
        let (got, changes) = fallback_with(cmd, &rules, &exists).expect("falls back");
        assert_eq!(got, "~/.klugutils/data/tatami/config/sysinfo.sh --short");
        assert_eq!(changes[0].old, "~/.config/tatami/sysinfo.sh");

        // Absolute and $HOME spellings too, and a script missing from the
        // new folder as well is left for the shell to report.
        let abs = format!(
            "{}/.config/tatami/sysinfo.sh; $HOME/.config/tatami/nope.sh",
            home.display()
        );
        let (got, changes) = fallback_with(&abs, &rules, &exists).expect("falls back");
        assert_eq!(
            got,
            format!(
                "{}/.klugutils/data/tatami/config/sysinfo.sh; $HOME/.config/tatami/nope.sh",
                home.display()
            )
        );
        assert_eq!(changes.len(), 1);

        // The old file still there (a machine with both): it is used.
        fs::create_dir_all(home.join(".config/tatami")).unwrap();
        fs::write(home.join(".config/tatami/sysinfo.sh"), "#!/bin/sh\n").unwrap();
        assert_eq!(fallback_with(cmd, &rules, &exists), None);

        // Nothing to do for a command that names no old folder.
        assert_eq!(fallback_with("ply-main", &rules, &exists), None);
    }

    #[test]
    fn no_fallback_before_the_move() {
        let dir = tempfile::tempdir().unwrap();
        let env = MapEnv::new().with_var("HOME", dir.path());
        assert!(runtime_rules(&env).is_empty());
    }

    #[test]
    fn a_new_folder_that_needs_quoting_gets_no_rule() {
        let moves = [(
            PathBuf::from("/home/u/.config/tatami"),
            PathBuf::from("/x/it's/config"),
        )];
        assert!(rules(&moves, &env()).is_empty());
    }
}
