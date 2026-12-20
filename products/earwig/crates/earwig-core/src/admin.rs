//! "Enable full capture" from the window: runs `earwig install`'s script
//! (see [`crate::install`]) as root through macOS's own administrator
//! prompt (`osascript`, `do shell script ... with administrator
//! privileges`). earwig never sees the password: macOS asks for it and
//! runs the script itself.
//!
//! The script is passed to AppleScript as an argument of its `run`
//! handler, not spliced into AppleScript source, so no quoting of the
//! script is involved. It is exactly the text `earwig install --dry-run`
//! prints ([`EnableCapture::preview`]).
//!
//! The prompt is run by an [`AdminRunner`], so the command construction
//! and the handling of cancel and failure are tested with a fake runner
//! (the real one is [`Osascript`]).

use crate::install::{InstallPlan, InstallState, InstallStatus};

/// macOS's script runner.
pub const OSASCRIPT: &str = "/usr/bin/osascript";

/// Why the administrator password is needed, in one sentence.
pub const WHY_PASSWORD: &str = "Reading network packets needs a one-time change to system device permissions (/dev/bpf*), which only an administrator can make; macOS asks for the password itself and earwig never sees it.";

/// Linux's sentence: the capability, and where the password is asked.
pub const WHY_PASSWORD_LINUX: &str = "Reading network packets on Linux needs the raw-socket capability, which only an administrator can grant, once: `earwig install` copies earwig to a capture helper that has it. sudo asks for your password in a terminal; earwig never sees it.";

/// Whether the window can ask for the password itself (macOS's prompt).
/// On Linux it cannot: the window names the command to run in a
/// terminal ([`TERMINAL_COMMAND`]), where sudo asks.
pub const IN_WINDOW: bool = cfg!(target_os = "macos");

/// What to run in a terminal to set capture up (Linux).
pub const TERMINAL_COMMAND: &str = "earwig install";

/// [`WHY_PASSWORD`] for this platform.
pub fn why_password() -> &'static str {
    if IN_WINDOW {
        WHY_PASSWORD
    } else {
        WHY_PASSWORD_LINUX
    }
}

/// The AppleScript program: runs its first argument as root via `/bin/sh
/// -c`, with the second as the prompt's text.
const APPLESCRIPT: [&str; 3] = [
    "on run argv",
    "do shell script (item 1 of argv) with prompt (item 2 of argv) with administrator privileges",
    "end run",
];

/// How the privileged run ended.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AdminOutcome {
    /// The script ran and succeeded; its output.
    Done(String),
    /// The user cancelled the password prompt. Nothing was changed.
    Cancelled,
    /// The prompt could not run, or the script failed.
    Failed(String),
}

/// Runs a program and returns (exit code, stdout, stderr).
pub trait AdminRunner {
    fn run(&self, program: &str, args: &[String]) -> std::io::Result<(i32, String, String)>;
}

/// The real runner: starts the program and waits (the user answers the
/// prompt meanwhile).
pub struct Osascript;

impl AdminRunner for Osascript {
    fn run(&self, program: &str, args: &[String]) -> std::io::Result<(i32, String, String)> {
        let out = std::process::Command::new(program)
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()?;
        Ok((
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ))
    }
}

/// The `osascript` arguments that run `script` as root after macOS's
/// administrator prompt showing `prompt`.
pub fn osascript_args(script: &str, prompt: &str) -> Vec<String> {
    let mut args: Vec<String> = APPLESCRIPT
        .iter()
        .flat_map(|line| ["-e".to_string(), line.to_string()])
        .collect();
    args.push(script.to_string());
    args.push(prompt.to_string());
    args
}

/// Did `osascript` fail because the user pressed Cancel? AppleScript
/// reports error -128 ("User canceled.").
pub fn is_cancel(code: i32, stderr: &str) -> bool {
    code != 0 && (stderr.contains("(-128)") || stderr.contains("User canceled"))
}

/// The install, prepared for the window: what will run, and running it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnableCapture {
    pub user: String,
    /// The script run as root (what `earwig install --dry-run` prints).
    pub script: String,
    /// The administrator prompt's text.
    pub prompt: String,
}

impl EnableCapture {
    /// For the current user (or `user`).
    pub fn new(user: Option<&str>) -> Result<EnableCapture, String> {
        let user = match user {
            Some(u) => u.to_string(),
            None => crate::platform::current_user().ok_or("cannot tell who the current user is")?,
        };
        let plan = InstallPlan::new(&user)?;
        Ok(EnableCapture {
            script: plan.install_script(),
            prompt: format!(
                "earwig wants to let {user} capture network packets (it adds {user} to the {} group and installs a boot job that makes /dev/bpf* readable by that group).",
                crate::install::GROUP
            ),
            user,
        })
    }

    /// What will happen, in a few lines, before the script itself.
    pub fn summary(&self) -> Vec<String> {
        if cfg!(target_os = "linux") {
            return linux_summary(&self.user);
        }
        vec![
            format!(
                "create the {} group if it does not exist, and add {} to it",
                crate::install::GROUP,
                self.user
            ),
            format!(
                "install a boot script ({}) and a launchd job ({}) that make /dev/bpf* readable by that group at every boot",
                crate::install::BOOT_SCRIPT,
                crate::install::PLIST
            ),
            "apply the permissions now".to_string(),
            "no keychain, certificate or network setting is changed; `earwig uninstall` removes it all"
                .to_string(),
        ]
    }

    /// The full text shown before running: the summary and the script.
    pub fn preview(&self) -> String {
        let mut s = String::new();
        for l in self.summary() {
            s.push_str("- ");
            s.push_str(&l);
            s.push('\n');
        }
        s.push('\n');
        s.push_str(&self.script);
        s
    }

    /// The program and arguments that will run.
    pub fn command(&self) -> (String, Vec<String>) {
        (
            OSASCRIPT.to_string(),
            osascript_args(&self.script, &self.prompt),
        )
    }

    /// Show the administrator prompt and run the script. Cancel changes
    /// nothing.
    pub fn run(&self, runner: &dyn AdminRunner) -> AdminOutcome {
        let (program, args) = self.command();
        match runner.run(&program, &args) {
            Err(e) => AdminOutcome::Failed(format!("could not show the administrator prompt: {e}")),
            Ok((code, _, err)) if is_cancel(code, &err) => AdminOutcome::Cancelled,
            Ok((0, out, _)) => AdminOutcome::Done(out),
            Ok((code, out, err)) => {
                let detail = [err.trim(), out.trim()]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n");
                AdminOutcome::Failed(format!("the install script failed (exit {code}): {detail}"))
            }
        }
    }
}

/// What `earwig install` does on Linux, in a few lines.
pub fn linux_summary(user: &str) -> Vec<String> {
    vec![
        format!(
            "copy earwig to {}, owned by root and runnable only by root and {user}'s own group",
            crate::install::HELPER
        ),
        format!(
            "give that copy one file capability, raw sockets ({}); earwig runs it only to read packets, and updating earwig leaves it as it is",
            crate::install::HELPER_CAPS
        ),
        "no group, service, certificate or network setting is changed; `earwig uninstall` removes it"
            .to_string(),
    ]
}

/// One message for the window after a run: what happened and what to do
/// next (log out and back in when the group is new to this session).
pub fn outcome_message(outcome: &AdminOutcome, after: &InstallStatus) -> String {
    match outcome {
        AdminOutcome::Cancelled => "Cancelled: nothing was changed.".to_string(),
        AdminOutcome::Failed(e) => format!("Not enabled: {e}"),
        AdminOutcome::Done(_) => match after.state {
            InstallState::Ready => {
                "Full capture is enabled. Attach again (or start a new session) to capture packets."
                    .to_string()
            }
            InstallState::NeedsRelogin => "Installed. Log out of macOS and back in (or restart) so this login gets the new group; then full capture works.".to_string(),
            _ => format!(
                "The script ran, but capture is not available yet: {}{}",
                after.summary,
                after
                    .next_step
                    .as_deref()
                    .map(|n| format!(" ({n})"))
                    .unwrap_or_default()
            ),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Records the call and answers as told. Never runs anything.
    struct Fake {
        answer: std::io::Result<(i32, String, String)>,
        calls: RefCell<Vec<(String, Vec<String>)>>,
    }

    impl Fake {
        fn new(answer: std::io::Result<(i32, String, String)>) -> Fake {
            Fake {
                answer,
                calls: RefCell::new(Vec::new()),
            }
        }
    }

    impl AdminRunner for Fake {
        fn run(&self, program: &str, args: &[String]) -> std::io::Result<(i32, String, String)> {
            self.calls
                .borrow_mut()
                .push((program.to_string(), args.to_vec()));
            match &self.answer {
                Ok(v) => Ok(v.clone()),
                Err(e) => Err(std::io::Error::new(e.kind(), e.to_string())),
            }
        }
    }

    fn plan() -> EnableCapture {
        EnableCapture::new(Some("alice")).unwrap()
    }

    #[test]
    fn command_passes_the_script_as_an_argument_not_as_source() {
        let p = plan();
        let (program, args) = p.command();
        assert_eq!(program, "/usr/bin/osascript");
        assert_eq!(
            &args[..6],
            &[
                "-e",
                "on run argv",
                "-e",
                "do shell script (item 1 of argv) with prompt (item 2 of argv) with administrator privileges",
                "-e",
                "end run"
            ]
        );
        // The script, unchanged: exactly what `earwig install --dry-run`
        // prints, quotes, heredocs and all.
        assert_eq!(args[6], InstallPlan::new("alice").unwrap().install_script());
        assert!(args[6].contains("TARGET_USER='alice'"));
        assert!(args[7].contains("alice") && args[7].contains("access_bpf"));
        assert_eq!(args.len(), 8);
        // Hostile text stays data: nothing is interpolated into AppleScript.
        let a = osascript_args("echo \"hi\" \\ end run", "say \"x\"");
        assert_eq!(a[6], "echo \"hi\" \\ end run");
        assert_eq!(a[7], "say \"x\"");
        // A user name that could escape the script's quoting is refused.
        assert!(EnableCapture::new(Some("bob'; rm -rf /")).is_err());
    }

    #[test]
    fn preview_shows_the_summary_and_the_whole_script() {
        let p = plan();
        let text = p.preview();
        if cfg!(target_os = "linux") {
            assert!(text.starts_with("- copy earwig to /usr/local/lib/earwig/earwig-capture"));
        } else {
            assert!(text.starts_with("- create the access_bpf group"));
        }
        assert!(text.ends_with(&p.script));
        assert!(text.contains("uninstall"));
    }

    #[test]
    fn linux_words_name_the_helper_and_the_terminal() {
        let s = linux_summary("alice").join("\n");
        assert!(s.contains(crate::install::HELPER) && s.contains("alice's own group"));
        assert!(s.contains("cap_net_raw+ep") && s.contains("earwig uninstall"));
        assert!(!s.contains("/dev/bpf") && !s.contains("macOS"));
        assert!(WHY_PASSWORD_LINUX.contains("terminal") && !WHY_PASSWORD_LINUX.contains("macOS"));
        assert_eq!(IN_WINDOW, cfg!(target_os = "macos"));
        assert_eq!(why_password() == WHY_PASSWORD, IN_WINDOW);
    }

    #[test]
    fn cancel_changes_nothing_and_says_so() {
        let f = Fake::new(Ok((
            1,
            String::new(),
            "0:91: execution error: User canceled. (-128)\n".into(),
        )));
        let out = plan().run(&f);
        assert_eq!(out, AdminOutcome::Cancelled);
        assert_eq!(f.calls.borrow().len(), 1);
        let st = crate::install::assess(&crate::install::InstallFacts {
            user: "alice".into(),
            ..Default::default()
        });
        assert_eq!(
            outcome_message(&out, &st),
            "Cancelled: nothing was changed."
        );
    }

    #[test]
    fn failure_and_success_messages() {
        let f = Fake::new(Ok((1, "partial\n".into(), "dseditgroup: boom\n".into())));
        let out = plan().run(&f);
        let AdminOutcome::Failed(msg) = &out else {
            panic!("{out:?}")
        };
        assert!(msg.contains("exit 1") && msg.contains("boom") && msg.contains("partial"));

        let f = Fake::new(Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "no osascript",
        )));
        assert!(matches!(plan().run(&f), AdminOutcome::Failed(m) if m.contains("no osascript")));

        let f = Fake::new(Ok((0, "earwig: installed.\n".into(), String::new())));
        let out = plan().run(&f);
        assert_eq!(out, AdminOutcome::Done("earwig: installed.\n".into()));
        let mut facts = crate::install::InstallFacts {
            user: "alice".into(),
            group_gid: Some(501),
            user_in_group: true,
            boot_script_installed: true,
            plist_installed: true,
            daemon_loaded: true,
            devices_group_readable: true,
            ..Default::default()
        };
        let relogin = crate::install::assess(&facts);
        assert!(outcome_message(&out, &relogin).contains("Log out"));
        facts.bpf_readable = true;
        let ready = crate::install::assess(&facts);
        assert!(outcome_message(&out, &ready).starts_with("Full capture is enabled"));
    }

    #[test]
    fn cancel_detection() {
        assert!(is_cancel(1, "execution error: User canceled. (-128)"));
        assert!(!is_cancel(0, "(-128)"));
        assert!(!is_cancel(1, "execution error: some other (-60007)"));
    }
}
