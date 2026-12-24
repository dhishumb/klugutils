//! A remote window: one that shows another computer's plyd, through
//! `ssh <dest> ply __bridge` (`bridge.rs` is the far end). Everything here
//! is the window's side and pure: which host, the ssh command line, what
//! the window calls itself, and what it refuses to do.
//!
//! A remote window drives the remote daemon over the protocol only. It
//! never starts, stops, swaps or follows a daemon, never writes the local
//! session records, and never reads this machine's disk on behalf of a
//! pane whose files are on the other one.

use ply_palette::Action;

/// What a remote window says for an action that would read this
/// machine's disk (or PATH) for a pane whose files are on the other one.
pub const NOT_HERE: &str = "not available on a remote window";

/// The host a remote window is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    /// What the window calls it: the `[remote] hosts` name, or the
    /// destination as typed.
    pub label: String,
    /// What `ssh` is given.
    pub dest: String,
    /// The `ply` the remote side runs (`ply`: the one on its PATH).
    pub ply: String,
}

/// `--host <name>`: a name from `[remote] hosts`, else the name itself as
/// an ssh destination.
pub fn resolve(name: &str, cfg: &ply_config::Remote) -> Result<Host, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("--host needs a host: a name from [remote] hosts or an ssh destination".into());
    }
    let host = match cfg.hosts.get(name) {
        Some(h) => Host {
            label: name.to_string(),
            dest: h.dest.trim().to_string(),
            ply: h.ply.clone().unwrap_or_else(|| "ply".into()),
        },
        None => Host {
            label: name.to_string(),
            dest: name.to_string(),
            ply: "ply".into(),
        },
    };
    check_dest(&host.dest)?;
    Ok(host)
}

/// A destination ssh may be given as its own argument: never one that
/// reads as an option (`-oProxyCommand=…`), never one with spaces or
/// control characters in it.
pub fn check_dest(dest: &str) -> Result<(), String> {
    if dest.is_empty() {
        return Err("an empty ssh destination".into());
    }
    if dest.starts_with('-') {
        return Err(format!(
            "`{dest}` is not an ssh destination: it starts with `-`"
        ));
    }
    if dest.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!(
            "`{dest}` is not an ssh destination: it has spaces or control characters"
        ));
    }
    Ok(())
}

/// The arguments after `ssh`. BatchMode: a window has no terminal, so ssh
/// must fail at once rather than wait for a password or a host-key answer
/// nobody can give. The keepalives notice a dead link within ~30 s. The
/// destination is one argument and nothing goes through a local shell;
/// the remote command is `<ply> __bridge`, run by the remote user's shell.
pub fn ssh_args(host: &Host) -> Vec<String> {
    vec![
        "-T".into(),
        "-o".into(),
        "BatchMode=yes".into(),
        "-o".into(),
        "ServerAliveInterval=10".into(),
        "-o".into(),
        "ServerAliveCountMax=3".into(),
        host.dest.clone(),
        remote_word(&host.ply),
        "__bridge".into(),
    ]
}

/// `ply` as one word for the remote shell: quoted unless it is plainly
/// safe, a leading `~/` left outside the quotes so the shell expands it.
/// Single quotes mean the same in sh, bash, zsh and fish.
pub fn remote_word(ply: &str) -> String {
    let safe = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "_-./+@%:,=".contains(c))
    };
    let quote = |s: &str| format!("'{}'", s.replace('\'', r"'\''"));
    match ply.strip_prefix("~/") {
        Some(rest) if safe(rest) => ply.to_string(),
        Some(rest) => format!("~/{}", quote(rest)),
        None if safe(ply) => ply.to_string(),
        None => quote(ply),
    }
}

/// Whether running ssh again could help.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Again {
    /// It would fail the same way: the remote machine refused this one
    /// (each try a failed login in its log, and enough of them a lockout
    /// by fail2ban or the like), its host key didn't verify, or there is
    /// no `ply` there that can bridge. Stop, and say what to fix.
    Never,
    /// The network, or nothing recognisable: try again, slower and slower.
    Later,
}

/// What ssh says on stderr when the remote machine refused this one.
/// Matched lowercased, anywhere in what it wrote.
const REFUSED: [&str; 9] = [
    "permission denied",
    "too many authentication failures",
    "authentication failed",
    "no supported authentication methods",
    "no more authentication methods",
    "access denied",
    "does not permit",
    "not allowed",
    "unable to negotiate",
];

/// What ssh says when the remote host's key didn't verify: unknown in
/// BatchMode, or changed since it was accepted.
const HOST_KEY: [&str; 3] = [
    "remote host identification has changed",
    "host key verification failed",
    "no matching host key type",
];

/// Why ssh ended before plyd answered, from its exit status and what it
/// wrote on stderr, and whether trying again could help. Only what looks
/// like the network is tried again: a refusal repeated every few seconds
/// would be thousands of failed logins on the other machine.
pub fn ssh_failure(host: &Host, code: Option<i32>, stderr: &str) -> (Again, String) {
    let dest = &host.dest;
    let lines: Vec<&str> = stderr
        .lines()
        .map(|l| l.trim().trim_matches('@').trim())
        .filter(|l| !l.is_empty())
        .collect();
    let first = lines.first().copied();
    let lower = stderr.to_lowercase();
    // The line that says it, else the first.
    let saying = |words: &[&str]| {
        lines
            .iter()
            .find(|l| {
                let l = l.to_lowercase();
                words.iter().any(|w| l.contains(w))
            })
            .or(lines.first())
            .copied()
            .unwrap_or("")
    };
    let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    // The remote shell found no `ply` (127) or couldn't run it (126), or
    // found one too old to know `__bridge`. A login succeeded each time,
    // and would again, to the same end.
    if matches!(code, Some(126 | 127)) || lower.contains("command not found") {
        return (
            Again::Never,
            format!(
                "no `{}` on {dest} for ssh commands: give its full path in [remote] hosts, e.g. {} = {{ dest = \"{dest}\", ply = \"~/.local/bin/ply\" }}",
                host.ply, host.label
            ),
        );
    }
    if lower.contains("unknown subcommand") && lower.contains("__bridge") {
        return (
            Again::Never,
            format!(
                "{dest}'s ply has no remote windows (no `__bridge`): install the same release on both"
            ),
        );
    }
    if has(&HOST_KEY) {
        return (
            Again::Never,
            format!(
                "{dest}'s host key did not verify ({}); check it with `ssh {dest}` in a terminal, then close this window and attach again",
                saying(&HOST_KEY)
            ),
        );
    }
    if has(&REFUSED) {
        return (
            Again::Never,
            format!(
                "ssh refused this machine ({}); fix access, then close this window and attach again",
                saying(&REFUSED)
            ),
        );
    }
    // ssh's own failure (255), killed (no code), or ended without a word:
    // the network, most likely.
    let again = match code {
        None | Some(0 | 255) => Again::Later,
        _ if first.is_none() => Again::Later,
        // The remote command ran and failed in a way not known here:
        // the same next time.
        Some(_) => Again::Never,
    };
    let text = match (first, code) {
        (Some(l), _) => format!("ssh {dest}: {l}"),
        (None, Some(c)) => format!("ssh {dest} ended before plyd answered (exit {c})"),
        (None, None) => format!("ssh {dest} ended before plyd answered"),
    };
    (again, text)
}

/// The notice while a remote window's link is down: it stays until the
/// window is attached again. `why`: the last attempt's failure.
pub fn reconnecting(host: &str, why: Option<&str>) -> String {
    match why {
        Some(w) => {
            format!("reconnecting to {host}… ({w}); its shells keep running; a key tries again now")
        }
        None => format!("reconnecting to {host}…; its shells keep running"),
    }
}

/// Whether the bridge's refusal says no plyd is serving there right now:
/// none running, or one bound but not yet saying which release it is.
/// That is also how a plyd restarting looks from here, so a window that
/// was attached waits on it a while ([`waiting`]) rather than stopping.
/// Matched on the bridge's words, which a bridge of any release since
/// remote windows began says the same way.
pub fn waits_for_daemon(refusal: &str) -> bool {
    refusal.starts_with("no plyd running on ") || refusal.contains("(it publishes no version)")
}

/// The notice while a remote window waits for the plyd there to start
/// again (`restart now` there, a reboot): it stays until the window is
/// back, or it stops waiting. Its shells are not promised: a cold restart
/// ends them, and the layout comes back with new ones.
pub fn waiting(host: &str, why: &str) -> String {
    format!("waiting for plyd on {host} to start again… ({why}); a key tries again now")
}

/// The notice when a remote window can't attach, or stopped trying.
pub fn lost(host: &str, why: &str) -> String {
    format!("{host}: {why}")
}

/// The session as the tab bar shows it: `host:session` in a remote
/// window, so the machine is never in doubt.
pub fn session_label(host: Option<&str>, session: Option<&str>) -> Option<String> {
    match (host, session) {
        (Some(h), Some(s)) => Some(format!("{h}:{s}")),
        (Some(h), None) => Some(format!("{h}:")),
        (None, s) => s.map(str::to_string),
    }
}

/// The OS window's title.
pub fn window_title(host: Option<&str>) -> String {
    match host {
        Some(h) => format!("{h}: ply"),
        None => "ply".into(),
    }
}

/// The palette's `attach <host>[:<session>]`: the host and the session,
/// if one was named.
pub fn attach_target(target: &str) -> (String, Option<String>) {
    match target.trim().split_once(':') {
        Some((h, s)) if !s.trim().is_empty() => (h.trim().to_string(), Some(s.trim().to_string())),
        Some((h, _)) => (h.trim().to_string(), None),
        None => (target.trim().to_string(), None),
    }
}

/// The palette's `remote <host> [<session>]`: the first word is the host
/// (`host:session` as `attach` takes it is read too), the rest the
/// session.
pub fn remote_target(target: &str) -> (String, Option<String>) {
    let target = target.trim();
    let (host, rest) = match target.split_once(char::is_whitespace) {
        Some((h, r)) => (h, r.trim()),
        None => (target, ""),
    };
    if rest.is_empty() {
        return attach_target(host);
    }
    (host.to_string(), Some(rest.to_string()))
}

/// A session name the window is handed as its own argument: never one
/// that reads as an option, never one with control characters.
pub fn check_session(session: &str) -> Result<(), String> {
    if session.trim().is_empty() {
        return Err("an empty session name".into());
    }
    if session.starts_with('-') {
        return Err(format!(
            "`{session}` is not a session name: it starts with `-`"
        ));
    }
    if session.chars().any(char::is_control) {
        return Err(format!(
            "`{session}` is not a session name: it has control characters"
        ));
    }
    Ok(())
}

/// What a new remote window is started with: `ply attach --host <name>
/// [<session>]`, each its own argument, no shell anywhere. The host goes
/// through [`resolve`] first (so through [`check_dest`]) and the session
/// through [`check_session`], here, before any window opens: a refusal
/// is said in the window that asked, not in one that opens and vanishes.
pub fn window_args(
    name: &str,
    session: Option<&str>,
    cfg: &ply_config::Remote,
) -> Result<(Host, Vec<String>), String> {
    let host = resolve(name, cfg)?;
    let mut args = vec!["attach".to_string(), "--host".into(), host.label.clone()];
    if let Some(s) = session {
        check_session(s)?;
        args.push(s.trim().to_string());
    }
    Ok((host, args))
}

/// The most `Host` names read from `~/.ssh/config` for the `remote`
/// picker, and the most of the file read: a picker, not a parser.
pub const SSH_CONFIG_HOSTS: usize = 200;
pub const SSH_CONFIG_READ: u64 = 256 * 1024;

/// `~/.ssh/config`.
pub fn ssh_config_path() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".ssh").join("config"))
}

/// The plain `Host` names in an ssh config file, in file order, each
/// once: no patterns (`*`, `?`, `!`), no `Match` blocks, no `Include`
/// followed. The file is only read — no host in it is ever contacted to
/// find out anything. A missing or unreadable file is no names; past
/// [`SSH_CONFIG_READ`] bytes or [`SSH_CONFIG_HOSTS`] names the rest is
/// left.
pub fn ssh_config_hosts(path: &std::path::Path) -> Vec<String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    if let Ok(f) = std::fs::File::open(path) {
        let _ = f.take(SSH_CONFIG_READ).read_to_end(&mut bytes);
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut names: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        // `Host a b`, `Host=a b`, `host  a`; the keyword in any case.
        let Some(word) = line.get(..4) else { continue };
        if !word.eq_ignore_ascii_case("host") {
            continue;
        }
        let rest = &line[4..];
        let Some(rest) = rest
            .strip_prefix(|c: char| c.is_whitespace() || c == '=')
            .map(|r| r.trim_start_matches(|c: char| c.is_whitespace() || c == '='))
        else {
            continue;
        };
        for name in rest.split_whitespace() {
            let name = name.trim_matches('"');
            if name.starts_with('#') {
                break;
            }
            if name.is_empty()
                || name.contains(['*', '?', '!'])
                || check_dest(name).is_err()
                || names.iter().any(|n| n == name)
            {
                continue;
            }
            names.push(name.to_string());
            if names.len() >= SSH_CONFIG_HOSTS {
                return names;
            }
        }
    }
    names
}

/// The `remote` picker's hosts: the `[remote] hosts` names first, then
/// the ssh config's names that aren't one of them.
pub fn picker_hosts(cfg: &ply_config::Remote, ssh_config: &[String]) -> Vec<String> {
    let mut names: Vec<String> = cfg.hosts.keys().cloned().collect();
    for n in ssh_config {
        if !names.contains(n) {
            names.push(n.clone());
        }
    }
    names
}

/// What a remote window on `host` refuses to do, in one line, or `None`
/// for an action it does as a local window would. Restarting or
/// upgrading the daemon is for a window on that machine; anything that
/// reads this machine's disk or PATH for a pane is not available yet.
pub fn refusal(action: &Action, host: &str) -> Option<String> {
    use Action::*;
    let word = crate::hint::word(action);
    match action {
        Restart | RestartNow | RestartAnyway | Upgrade => Some(format!(
            "{word}: refused in a remote window (it would restart {host}'s plyd); do it in a window on {host}"
        )),
        Unlock => Some(format!(
            "{word}: do it in a window on {host}, where its keychain asks"
        )),
        // `inspect` asks a plyd on a connection of its own, which from
        // here would be this machine's, about a pane it doesn't have.
        InspectPane => Some(format!(
            "{word}: refused in a remote window (it would ask this computer's plyd about {host}'s pane); run `ply inspect` on {host}"
        )),
        // The file finder and ripgrep walk this disk; the AI sidecar is a
        // binary found here and fed files written here; `diff` checks its
        // arguments here.
        Files | Ripgrep | AiRight | AiDown | FixLast | Diff(_) => {
            Some(format!("{word}: {NOT_HERE}"))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(text: &str) -> ply_config::Remote {
        ply_config::parse(text).unwrap().remote
    }

    /// `[remote] hosts` names a host; any other name is a destination.
    #[test]
    fn a_host_is_a_configured_name_or_a_destination() {
        let c = cfg("[remote]\nhosts = { mini = \"me@mac-mini\", \
             work = { dest = \"work-mac\", ply = \"~/.local/bin/ply\" } }\n");
        assert_eq!(
            resolve("mini", &c).unwrap(),
            Host {
                label: "mini".into(),
                dest: "me@mac-mini".into(),
                ply: "ply".into()
            }
        );
        assert_eq!(resolve("work", &c).unwrap().ply, "~/.local/bin/ply");
        // Not in the table: used as typed.
        assert_eq!(
            resolve("box.tailnet.ts.net", &c).unwrap(),
            Host {
                label: "box.tailnet.ts.net".into(),
                dest: "box.tailnet.ts.net".into(),
                ply: "ply".into()
            }
        );
        assert_eq!(
            resolve("me@arch", &ply_config::Remote::default())
                .unwrap()
                .dest,
            "me@arch"
        );
    }

    /// ssh is never handed an option where its destination goes, from
    /// the command line or the config.
    #[test]
    fn a_destination_that_reads_as_an_option_is_refused() {
        let none = ply_config::Remote::default();
        for bad in ["-oProxyCommand=touch /tmp/x", "-p", "host name", "a\tb", ""] {
            assert!(resolve(bad, &none).is_err(), "{bad:?} accepted");
        }
        let c = cfg("[remote]\nhosts = { evil = \"-oProxyCommand=x\" }\n");
        let e = resolve("evil", &c).unwrap_err();
        assert!(e.contains("starts with `-`"), "{e}");
    }

    #[test]
    fn the_ssh_command_is_batch_mode_with_keepalives_and_one_destination() {
        let h = Host {
            label: "w".into(),
            dest: "me@work".into(),
            ply: "ply".into(),
        };
        assert_eq!(
            ssh_args(&h),
            [
                "-T",
                "-o",
                "BatchMode=yes",
                "-o",
                "ServerAliveInterval=10",
                "-o",
                "ServerAliveCountMax=3",
                "me@work",
                "ply",
                "__bridge"
            ]
        );
        let h = Host {
            ply: "/Applications/My Apps/ply".into(),
            ..h
        };
        assert_eq!(ssh_args(&h)[8], "'/Applications/My Apps/ply'");
    }

    #[test]
    fn the_remote_ply_is_one_word_for_any_shell() {
        assert_eq!(remote_word("ply"), "ply");
        assert_eq!(remote_word("~/.local/bin/ply"), "~/.local/bin/ply");
        assert_eq!(remote_word("~/my apps/ply"), "~/'my apps/ply'");
        assert_eq!(remote_word("/opt/x;rm -rf ~"), "'/opt/x;rm -rf ~'");
        assert_eq!(remote_word("it's"), r"'it'\''s'");
    }

    #[test]
    fn ssh_failures_say_what_to_do() {
        let h = Host {
            label: "work".into(),
            dest: "work-mac".into(),
            ply: "ply".into(),
        };
        assert_eq!(
            ssh_failure(&h, Some(255), "me@work-mac: Permission denied (publickey).\n"),
            (
                Again::Never,
                "ssh refused this machine (me@work-mac: Permission denied (publickey).); fix access, then close this window and attach again".into()
            )
        );
        assert_eq!(
            ssh_failure(
                &h,
                Some(255),
                "ssh: connect to host work-mac port 22: Operation timed out\n"
            ),
            (
                Again::Later,
                "ssh work-mac: ssh: connect to host work-mac port 22: Operation timed out".into()
            )
        );
        let (again, missing) = ssh_failure(&h, Some(127), "zsh:1: command not found: ply\n");
        assert_eq!(again, Again::Never);
        assert!(
            missing.starts_with("no `ply` on work-mac for ssh commands"),
            "{missing}"
        );
        assert!(missing.contains("work = { dest = \"work-mac\", ply = \"~/.local/bin/ply\" }"));
        let (again, old) = ssh_failure(
            &h,
            Some(1),
            "Error: unknown subcommand: __bridge. Try `ply help`.\n",
        );
        assert_eq!(again, Again::Never);
        assert!(old.contains("no `__bridge`"), "{old}");
        assert_eq!(
            ssh_failure(&h, Some(1), ""),
            (
                Again::Later,
                "ssh work-mac ended before plyd answered (exit 1)".into()
            )
        );
    }

    /// What ssh says, sorted: a refusal of this machine (each try a failed
    /// login there) or a host key that didn't verify is never tried
    /// again; what looks like the network is.
    #[test]
    fn only_the_network_is_tried_again() {
        let h = Host {
            label: "mini".into(),
            dest: "me@mini".into(),
            ply: "ply".into(),
        };
        let never = [
            "me@mini: Permission denied (publickey,password,keyboard-interactive).",
            "Received disconnect from 10.0.0.2 port 22:2: Too many authentication failures\nDisconnected from 10.0.0.2 port 22",
            "me@mini: Permission denied (publickey).\r\n",
            "No supported authentication methods available (server sent: publickey)",
            "tailscale: tailnet policy does not permit you to SSH to this node",
            "Unable to negotiate with 10.0.0.2 port 22: no matching key exchange method found.",
            "No ED25519 host key is known for mini and you have requested strict checking.\nHost key verification failed.",
            "@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@\n\
             @    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\n\
             @@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@\n\
             IT IS POSSIBLE THAT SOMEONE IS DOING SOMETHING NASTY!",
        ];
        for said in never {
            let (again, text) = ssh_failure(&h, Some(255), said);
            assert_eq!(again, Again::Never, "{said:?} -> {text}");
            assert!(
                text.ends_with("then close this window and attach again"),
                "{text}"
            );
        }
        let (_, changed) = ssh_failure(&h, Some(255), never[7]);
        assert!(
            changed.starts_with(
                "me@mini's host key did not verify (WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!)"
            ),
            "{changed}"
        );
        let later = [
            "ssh: connect to host mini port 22: Connection refused",
            "ssh: connect to host mini port 22: Operation timed out",
            "ssh: connect to host mini port 22: No route to host",
            "ssh: connect to host mini port 22: Network is unreachable",
            "ssh: Could not resolve hostname mini: nodename nor servname provided, or not known",
            "kex_exchange_identification: read: Connection reset by peer",
            "Connection closed by 10.0.0.2 port 22",
            "client_loop: send disconnect: Broken pipe",
            "Timeout, server mini not responding.",
            "",
        ];
        for said in later {
            let (again, text) = ssh_failure(&h, Some(255), said);
            assert_eq!(again, Again::Later, "{said:?} -> {text}");
        }
        // Killed, with nothing said: the link.
        assert_eq!(ssh_failure(&h, None, "").0, Again::Later);
        // The remote command ran and failed in a way not known here.
        assert_eq!(ssh_failure(&h, Some(3), "something odd").0, Again::Never);
    }

    /// No plyd there (stopped, restarting, or bound and not yet saying
    /// its release) is what a window that was attached waits on; every
    /// other refusal stops it, as before.
    #[test]
    fn only_no_plyd_there_is_waited_for() {
        assert!(waits_for_daemon(&crate::bridge::no_plyd("mini")));
        assert!(waits_for_daemon(
            "mini runs a plyd older than ply 3.32.0 (it publishes no version): type `upgrade` in a ply window on mini, then attach again"
        ));
        for other in [
            "mini runs ply 3.32.0 (protocol 34) and this computer ply 3.31.0 (protocol 33): update ply here (./klug update), then try again",
            "ssh refused this machine (me@mini: Permission denied (publickey).); fix access, then close this window and attach again",
            "no `ply` on mini for ssh commands: give its full path in [remote] hosts, e.g. …",
            "mini runs ply 3.31.0, this window is ply 3.30.0: install the same release on both",
        ] {
            assert!(!waits_for_daemon(other), "{other}");
        }
        assert_eq!(
            waiting("mini", &crate::bridge::no_plyd("mini")),
            "waiting for plyd on mini to start again… (no plyd running on mini (open ply there once to start it)); a key tries again now"
        );
    }

    /// The host is on the tab bar and in the title: typing into the wrong
    /// machine's shell is the way this could hurt.
    #[test]
    fn a_remote_window_names_its_host() {
        assert_eq!(
            session_label(Some("work"), Some("main")).as_deref(),
            Some("work:main")
        );
        assert_eq!(session_label(None, Some("main")).as_deref(), Some("main"));
        assert_eq!(session_label(None, None), None);
        assert_eq!(window_title(Some("work")), "work: ply");
        assert_eq!(window_title(None), "ply");
    }

    #[test]
    fn attach_names_a_host_and_maybe_a_session() {
        assert_eq!(attach_target("work"), ("work".into(), None));
        assert_eq!(
            attach_target("work:main"),
            ("work".into(), Some("main".into()))
        );
        assert_eq!(
            attach_target(" me@box : dev "),
            ("me@box".into(), Some("dev".into()))
        );
        assert_eq!(attach_target("work:"), ("work".into(), None));
    }

    /// Restarts and upgrades of the remote daemon are refused with a
    /// reason; this machine's disk isn't read for a remote pane; the rest
    /// (panes, tabs, sessions, peek, copy, search, themes) works.
    #[test]
    fn a_remote_window_refuses_what_it_must() {
        for a in [
            Action::Restart,
            Action::RestartNow,
            Action::RestartAnyway,
            Action::Upgrade,
        ] {
            let why = refusal(&a, "work").unwrap_or_else(|| panic!("{a:?} allowed"));
            assert!(why.contains("refused in a remote window"), "{why}");
            assert!(why.contains("on work"), "{why}");
        }
        assert_eq!(
            refusal(&Action::RestartNow, "work").unwrap(),
            "restart now: refused in a remote window (it would restart work's plyd); do it in a window on work"
        );
        for a in [
            Action::Files,
            Action::Ripgrep,
            Action::AiRight,
            Action::AiDown,
            Action::FixLast,
            Action::Diff(vec![]),
        ] {
            let why = refusal(&a, "work").unwrap_or_else(|| panic!("{a:?} allowed"));
            assert!(why.ends_with(NOT_HERE), "{why}");
        }
        assert_eq!(
            refusal(&Action::InspectPane, "work").unwrap(),
            "inspect: refused in a remote window (it would ask this computer's plyd about work's pane); run `ply inspect` on work"
        );
        assert!(
            refusal(&Action::Unlock, "work")
                .unwrap()
                .contains("on work")
        );
        for a in [
            Action::SplitRight,
            Action::NewTab,
            Action::Sessions,
            Action::Peek(None),
            Action::PeekNewest,
            Action::CopyMode,
            Action::Search,
            Action::Themes,
            Action::History,
            Action::ClearAllSessions,
            Action::Attach("other".into()),
            // From a remote window, `remote` opens another window from
            // this computer, over this computer's ssh, as anywhere.
            Action::Remote(None),
            Action::Remote(Some("other".into())),
        ] {
            assert_eq!(refusal(&a, "work"), None, "{a:?} refused");
        }
    }

    /// `remote megabox` starts `ply attach --host megabox`, each word its
    /// own argument (`launch_window` runs it with no shell); a session
    /// after the host, or `host:session`, is one more argument.
    #[test]
    fn remote_megabox_is_ply_attach_with_plain_arguments() {
        let c = cfg("[remote]\nhosts = { megabox = \"me@megabox.lan\" }\n");
        let args = |name: &str, session: Option<&str>| window_args(name, session, &c).map(|x| x.1);
        assert_eq!(
            args("megabox", None).unwrap(),
            ["attach", "--host", "megabox"]
        );
        let (host, _) = window_args("megabox", None, &c).unwrap();
        assert_eq!(host.dest, "me@megabox.lan");
        assert_eq!(
            args("megabox", Some("work")).unwrap(),
            ["attach", "--host", "megabox", "work"]
        );
        // Not in the table: the destination as typed.
        assert_eq!(
            args("me@other", None).unwrap(),
            ["attach", "--host", "me@other"]
        );
        assert_eq!(remote_target("megabox"), ("megabox".into(), None));
        assert_eq!(
            remote_target(" megabox  my work "),
            ("megabox".into(), Some("my work".into()))
        );
        assert_eq!(
            remote_target("megabox:work"),
            ("megabox".into(), Some("work".into()))
        );
    }

    /// What would reach ssh or the new window as an option, or as two
    /// words, is refused here, with the reason, before any window opens.
    #[test]
    fn a_destination_or_session_that_reads_as_an_option_is_refused() {
        let c = cfg("[remote]\nhosts = { spaced = \"me box\", dashed = \"-oProxyCommand=x\" }\n");
        for (name, says) in [
            ("-oProxyCommand=touch /tmp/x", "starts with `-`"),
            ("dashed", "starts with `-`"),
            ("spaced", "has spaces"),
            ("", "--host needs a host"),
        ] {
            let why = window_args(name, None, &c).unwrap_err();
            assert!(why.contains(says), "{name:?}: {why}");
        }
        for (session, says) in [
            ("--host=evil", "starts with `-`"),
            ("-x", "starts with `-`"),
            ("a\u{7}b", "control characters"),
        ] {
            let why = window_args("box", Some(session), &c).unwrap_err();
            assert!(why.contains(says), "{session:?}: {why}");
        }
    }

    /// A short scratch file of the test's own.
    fn scratch_file(tag: &str, text: &[u8]) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("ply-sshcfg-{}-{tag}", std::process::id()));
        std::fs::write(&p, text).unwrap();
        p
    }

    /// `~/.ssh/config`'s plain `Host` names, in file order, once each;
    /// patterns, negations and what can't be a destination are left out,
    /// and nothing is followed (`Include`) or connected to.
    #[test]
    fn the_ssh_config_gives_its_plain_host_names() {
        let p = scratch_file(
            "plain",
            b"# my hosts\n\
              Host megabox mini\n  HostName 10.0.0.2\n  User me\n\
              Host *\n  ServerAliveInterval 30\n\
              host web-? !bad db1 # db2\n\
              HOST=\"quoted\"\n\
              Host = spaced-eq\n\
              Hostname not-a-host\n\
              Match host foo\n\
              Include ~/.ssh/other\n\
              Host mini -dash\n",
        );
        assert_eq!(
            ssh_config_hosts(&p),
            ["megabox", "mini", "db1", "quoted", "spaced-eq"]
        );
        let _ = std::fs::remove_file(&p);
        // No file: no names, no error.
        assert!(ssh_config_hosts(std::path::Path::new("/nonexistent/ply/ssh_config")).is_empty());
    }

    /// At most [`SSH_CONFIG_HOSTS`] names, and nothing past the first
    /// [`SSH_CONFIG_READ`] bytes of a file however big.
    #[test]
    fn the_ssh_config_reader_is_bounded() {
        let many: String = (0..500).map(|i| format!("Host h{i}\n")).collect();
        let p = scratch_file("many", many.as_bytes());
        let names = ssh_config_hosts(&p);
        assert_eq!(names.len(), SSH_CONFIG_HOSTS);
        assert_eq!(names.last().unwrap(), &format!("h{}", SSH_CONFIG_HOSTS - 1));
        let _ = std::fs::remove_file(&p);

        // A megabyte of comment, then a host: never reached.
        let mut huge = b"Host first\n".to_vec();
        huge.extend(std::iter::repeat_n(b'#', 1 << 20));
        huge.extend_from_slice(b"\nHost after\n");
        let p = scratch_file("huge", &huge);
        assert_eq!(ssh_config_hosts(&p), ["first"]);
        let _ = std::fs::remove_file(&p);
    }

    /// The picker: the `[remote] hosts` names first (the config's order),
    /// then the ssh config's that aren't one of them.
    #[test]
    fn the_picker_lists_config_hosts_then_ssh_config_hosts() {
        let c = cfg("[remote]\nhosts = { work = \"w\", megabox = \"m\" }\n");
        let ssh = ["mini".to_string(), "megabox".to_string(), "pi".to_string()];
        assert_eq!(picker_hosts(&c, &ssh), ["megabox", "work", "mini", "pi"]);
    }
}
