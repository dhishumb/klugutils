//! `earwig install`: the one step that needs root, so packet capture
//! works afterwards without it.
//!
//! macOS creates its BPF devices (`/dev/bpf*`) on demand, owned
//! `root:wheel` with mode 0600, and devfs cannot be told otherwise. Like
//! Wireshark's ChmodBPF (which this mirrors), earwig installs:
//!
//! - an `access_bpf` group (shared with Wireshark if it already exists)
//!   with the user added to it;
//! - a boot script, `/Library/Application Support/earwig/ChmodBPF`, that
//!   pre-creates the BPF devices and gives that group read access (enough
//!   to capture; sending raw packets still needs root, unlike Wireshark's
//!   read-write default);
//! - a launchd daemon, `/Library/LaunchDaemons/local.earwig.ChmodBPF.plist`,
//!   that runs the script at every boot.
//!
//! This module only generates those files and the root script that
//! installs or removes them, and judges the current state from facts the
//! platform layer gathers without privileges. Running the script (through
//! `sudo`) is up to the caller; `earwig install --dry-run` prints it.

use serde::{Deserialize, Serialize};

use crate::platform::BpfProbe;

pub const GROUP: &str = "access_bpf";
pub const LABEL: &str = "local.earwig.ChmodBPF";
pub const DIR: &str = "/Library/Application Support/earwig";
pub const BOOT_SCRIPT: &str = "/Library/Application Support/earwig/ChmodBPF";
pub const PLIST: &str = "/Library/LaunchDaemons/local.earwig.ChmodBPF.plist";
/// The boot script's version, in its second line. It changes whenever the
/// script does, so `earwig install --status` (and `klug status`) can say
/// that capture was set up by an older earwig whose script differs
/// ([`InstallFacts::boot_script_current`]); `earwig install` replaces it.
/// The script holds no path to the binary, so upgrades never need it.
pub const BOOT_SCRIPT_VERSION: u32 = 2;
/// Wireshark's equivalent daemon; when present, uninstall leaves the
/// group and device permissions alone.
pub const WIRESHARK_PLIST: &str = "/Library/LaunchDaemons/org.wireshark.ChmodBPF.plist";

/// A user name safe to put in a shell script and pass to `dseditgroup`.
pub fn valid_user(user: &str) -> bool {
    !user.is_empty()
        && user.len() <= 255
        && !user.starts_with('-')
        && user
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-')
}

/// The privileged scripts and files for one user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallPlan {
    pub user: String,
}

impl InstallPlan {
    pub fn new(user: &str) -> Result<InstallPlan, String> {
        if !valid_user(user) {
            return Err(format!("not a valid user name: {user:?}"));
        }
        Ok(InstallPlan {
            user: user.to_string(),
        })
    }

    /// The script launchd runs as root at boot.
    pub fn boot_script(&self) -> String {
        format!(
            r#"#!/bin/sh
# earwig ChmodBPF version {BOOT_SCRIPT_VERSION}
# Installed by `earwig install`; run as root at boot by the launchd job
# {LABEL}. Removed by `earwig uninstall`.
#
# macOS creates /dev/bpf* on demand, owned root:wheel with mode 0600.
# As Wireshark's ChmodBPF does: open each device once so the next one is
# created, then give the {GROUP} group read access. Reading is enough to
# capture packets; sending them still needs root.
PATH=/usr/bin:/bin:/usr/sbin:/sbin
export PATH
MAX=256
SYSMAX=$(sysctl -n debug.bpf_maxdevices 2>/dev/null || echo 256)
case "$SYSMAX" in
    ''|*[!0-9]*) SYSMAX=256 ;;
esac
if [ "$SYSMAX" -lt "$MAX" ]; then
    MAX=$SYSMAX
fi
i=0
while [ "$i" -lt "$MAX" ]; do
    true 2>/dev/null < "/dev/bpf$i" || true
    i=$((i + 1))
done
chgrp {GROUP} /dev/bpf*
chmod g+r /dev/bpf*
"#
        )
    }

    /// The launchd job.
    pub fn plist(&self) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{LABEL}</string>
	<key>ProgramArguments</key>
	<array>
		<string>/bin/sh</string>
		<string>{BOOT_SCRIPT}</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
</dict>
</plist>
"#
        )
    }

    /// The script `earwig install` runs as root. Idempotent.
    pub fn install_script(&self) -> String {
        let user = &self.user;
        let boot = self.boot_script();
        let plist = self.plist();
        format!(
            r#"#!/bin/sh
# earwig install: let user '{user}' capture packets without sudo.
# Creates the {GROUP} group (unless it exists), adds the user, installs a
# boot script and a launchd job that give that group read access to
# /dev/bpf* at every boot, and applies it now. Safe to run again.
set -eu
PATH=/usr/bin:/bin:/usr/sbin:/sbin
export PATH
GROUP={GROUP}
TARGET_USER='{user}'
DIR='{DIR}'
BOOT='{BOOT_SCRIPT}'
LABEL={LABEL}
PLIST='{PLIST}'

if [ "$(id -u)" -ne 0 ]; then
    echo "earwig install: must run as root" >&2
    exit 1
fi

mkdir -p "$DIR"
chown root:wheel "$DIR"
chmod 755 "$DIR"

# 1. The group (Wireshark's ChmodBPF uses the same one).
if ! dscl . -read "/Groups/$GROUP" >/dev/null 2>&1; then
    gid=$(dscl . -list /Groups PrimaryGroupID | awk 'BEGIN {{ g = 100 }} {{ used[$2] = 1 }} END {{ while (g in used) g++; print g }}')
    dseditgroup -q -o create -i "$gid" -r 'BPF device access ACL' "$GROUP"
    touch "$DIR/created-group"
fi

# 2. The user joins it.
if ! dseditgroup -o checkmember -m "$TARGET_USER" "$GROUP" >/dev/null 2>&1; then
    dseditgroup -q -o edit -a "$TARGET_USER" -t user "$GROUP"
    echo "$TARGET_USER" >> "$DIR/added-users"
fi

# 3. The boot script.
cat > "$DIR/ChmodBPF.new" <<'EARWIG_BOOT_SCRIPT'
{boot}EARWIG_BOOT_SCRIPT
chown root:wheel "$DIR/ChmodBPF.new"
chmod 755 "$DIR/ChmodBPF.new"
mv -f "$DIR/ChmodBPF.new" "$BOOT"

# 4. The launchd job.
cat > "$DIR/plist.new" <<'EARWIG_PLIST'
{plist}EARWIG_PLIST
chown root:wheel "$DIR/plist.new"
chmod 644 "$DIR/plist.new"
mv -f "$DIR/plist.new" "$PLIST"

# 5. (Re)load the job, and apply the permissions now as well.
launchctl bootout "system/$LABEL" >/dev/null 2>&1 || true
launchctl bootstrap system "$PLIST"
/bin/sh "$BOOT"

echo "earwig: installed. '$TARGET_USER' can now capture packets without sudo."
echo "earwig: if 'earwig caps' still says reduced mode, log out and back in."
"#
        )
    }
}

/// The script `earwig uninstall` runs as root. Removes what install
/// added (for every user it added); the group is deleted only if earwig
/// created it and Wireshark's ChmodBPF is not installed.
pub fn uninstall_script() -> String {
    format!(
        r#"#!/bin/sh
# earwig uninstall: remove the launchd job and boot script that `earwig
# install` added, take back group memberships it added, and (unless
# Wireshark's ChmodBPF is installed) restore /dev/bpf* to root:wheel 0600
# and delete the {GROUP} group if earwig created it.
set -eu
PATH=/usr/bin:/bin:/usr/sbin:/sbin
export PATH
GROUP={GROUP}
DIR='{DIR}'
LABEL={LABEL}
PLIST='{PLIST}'
WIRESHARK_PLIST='{WIRESHARK_PLIST}'

if [ "$(id -u)" -ne 0 ]; then
    echo "earwig uninstall: must run as root" >&2
    exit 1
fi

launchctl bootout "system/$LABEL" >/dev/null 2>&1 || true
rm -f "$PLIST"

if [ -f "$DIR/added-users" ]; then
    while IFS= read -r u; do
        if [ -n "$u" ]; then
            dseditgroup -q -o edit -d "$u" -t user "$GROUP" >/dev/null 2>&1 || true
        fi
    done < "$DIR/added-users"
fi

if [ -f "$WIRESHARK_PLIST" ]; then
    echo "earwig: Wireshark's ChmodBPF is installed; leaving the $GROUP group and /dev/bpf* to it."
else
    if [ -f "$DIR/created-group" ] && dscl . -read "/Groups/$GROUP" >/dev/null 2>&1; then
        dseditgroup -q -o delete "$GROUP"
    fi
    chgrp wheel /dev/bpf* 2>/dev/null || true
    chmod g-rw /dev/bpf* 2>/dev/null || true
fi

rm -rf "$DIR"
echo "earwig: uninstalled."
"#
    )
}

/// What can be observed about the install, without privileges.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallFacts {
    pub user: String,
    /// The `access_bpf` group's gid, if the group exists.
    pub group_gid: Option<u32>,
    /// The user is a member of the group (directory services).
    pub user_in_group: bool,
    /// This process already has the group (membership takes effect at
    /// the next login).
    pub process_in_group: bool,
    pub boot_script_installed: bool,
    /// The installed boot script is the one this earwig would install
    /// (same [`BOOT_SCRIPT_VERSION`] and text). False when none is
    /// installed, or it came from an older earwig.
    #[serde(default)]
    pub boot_script_current: bool,
    pub plist_installed: bool,
    /// launchd knows the job.
    pub daemon_loaded: bool,
    pub wireshark_chmodbpf: bool,
    /// `/dev/bpf0` belongs to the group and is group-readable.
    pub devices_group_readable: bool,
    /// A BPF device could be opened for reading.
    pub bpf_readable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallState {
    /// Capture works for this user.
    Ready,
    /// Installed, but this login session does not have the group yet.
    NeedsRelogin,
    /// Some pieces are missing or the permissions are not applied.
    Partial,
    NotInstalled,
}

/// The install state and what to do about it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallStatus {
    pub state: InstallState,
    /// One line.
    pub summary: String,
    /// What to run or do next, if anything.
    pub next_step: Option<String>,
    pub facts: InstallFacts,
}

/// Judge the install from the facts.
pub fn assess(f: &InstallFacts) -> InstallStatus {
    let ours = f.boot_script_installed && f.plist_installed;
    let (state, summary, next) = if f.bpf_readable {
        let how = if ours {
            "earwig's ChmodBPF job"
        } else if f.wireshark_chmodbpf {
            "Wireshark's ChmodBPF"
        } else {
            "existing /dev/bpf* permissions"
        };
        (
            InstallState::Ready,
            format!("packet capture available to {} (via {how})", f.user),
            None,
        )
    } else if !ours && f.group_gid.is_none() {
        (
            InstallState::NotInstalled,
            format!(
                "/dev/bpf* is not readable by {} and `earwig install` has not been run",
                f.user
            ),
            Some("run `earwig install` (asks for your password once)".to_string()),
        )
    } else if !ours && f.wireshark_chmodbpf && !f.user_in_group {
        (
            InstallState::NotInstalled,
            format!(
                "Wireshark's ChmodBPF is installed but {} is not in the {GROUP} group",
                f.user
            ),
            Some("run `earwig install` to add yourself to it".to_string()),
        )
    } else if (ours || f.wireshark_chmodbpf)
        && f.user_in_group
        && f.devices_group_readable
        && !f.process_in_group
    {
        (
            InstallState::NeedsRelogin,
            format!(
                "installed; {} is in {GROUP}, but this login session does not have the group yet",
                f.user
            ),
            Some("log out and back in (or restart), then check `earwig caps`".to_string()),
        )
    } else {
        let mut missing = Vec::new();
        if f.group_gid.is_none() {
            missing.push(format!("the {GROUP} group"));
        } else if !f.user_in_group {
            missing.push(format!("{} in the {GROUP} group", f.user));
        }
        if !f.boot_script_installed && !f.wireshark_chmodbpf {
            missing.push("the boot script".to_string());
        }
        if !f.plist_installed && !f.wireshark_chmodbpf {
            missing.push("the launchd job".to_string());
        } else if f.plist_installed && !f.daemon_loaded {
            missing.push("the launchd job is not loaded".to_string());
        }
        if !f.devices_group_readable {
            missing.push(format!("/dev/bpf* readable by {GROUP}"));
        }
        let summary = if missing.is_empty() {
            format!(
                "installed, but /dev/bpf* still cannot be opened by {}",
                f.user
            )
        } else {
            format!("partly installed; missing: {}", missing.join(", "))
        };
        (
            InstallState::Partial,
            summary,
            Some("run `earwig install` again to repair it (or restart)".to_string()),
        )
    };
    // Set up by an older earwig: still works, but its boot script is not
    // the one this earwig installs.
    let older = f.boot_script_installed && !f.boot_script_current;
    // Logging out again (NeedsRelogin) stays the next step; the older
    // script is only named then.
    let (summary, next) = match state {
        InstallState::Ready if older => (
            format!("{summary}; set up by an older earwig (its boot script differs)"),
            Some(
                "run `earwig install` again to update it (asks for your password once)".to_string(),
            ),
        ),
        InstallState::NeedsRelogin if older => (
            format!("{summary}; set up by an older earwig (its boot script differs)"),
            next,
        ),
        _ => (summary, next),
    };
    InstallStatus {
        state,
        summary,
        next_step: next,
        facts: f.clone(),
    }
}

/// Whether the boot script at `path` is the one this earwig installs.
pub fn boot_script_current_at(path: &std::path::Path) -> bool {
    // The script is a few hundred bytes; anything large is not it.
    match std::fs::metadata(path) {
        Ok(m) if m.len() <= 64 * 1024 => {}
        _ => return false,
    }
    std::fs::read_to_string(path).is_ok_and(|have| {
        // The script does not depend on the user.
        InstallPlan::new("nobody").is_ok_and(|p| have == p.boot_script())
    })
}

/// Gather the facts for `user` (default: the current user) and assess.
pub fn status(user: Option<&str>) -> InstallStatus {
    assess(&crate::platform::install_facts(user))
}

/// Was a BPF device openable (or merely busy) according to a probe?
pub fn probe_ok(p: &BpfProbe) -> bool {
    matches!(p, BpfProbe::Readable(_) | BpfProbe::Busy)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> InstallPlan {
        InstallPlan::new("alice").unwrap()
    }

    #[test]
    fn user_names_are_validated() {
        for ok in ["alice", "a.b-c_d", "_svc", "User1"] {
            assert!(valid_user(ok), "{ok}");
        }
        for bad in ["", "-rf", "a b", "a'b", "a;rm", "a$(x)", "ü", "a/b"] {
            assert!(InstallPlan::new(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn install_script_has_every_step_in_order() {
        let s = plan().install_script();
        assert!(s.starts_with("#!/bin/sh\n"));
        assert!(s.contains("set -eu"));
        assert!(s.contains("TARGET_USER='alice'"));
        let steps = [
            "id -u",
            "dseditgroup -q -o create",
            "dseditgroup -q -o edit -a \"$TARGET_USER\" -t user \"$GROUP\"",
            "<<'EARWIG_BOOT_SCRIPT'",
            "<<'EARWIG_PLIST'",
            "launchctl bootout \"system/$LABEL\"",
            "launchctl bootstrap system \"$PLIST\"",
            "/bin/sh \"$BOOT\"",
        ];
        let mut at = 0;
        for step in steps {
            let i = s[at..]
                .find(step)
                .unwrap_or_else(|| panic!("missing or out of order: {step}"));
            at += i;
        }
        // The embedded files are verbatim, and the heredoc delimiters do
        // not appear inside them.
        assert!(s.contains(&plan().boot_script()));
        assert!(s.contains(&plan().plist()));
        assert!(!plan().boot_script().contains("EARWIG_BOOT_SCRIPT"));
        assert!(!plan().plist().contains("EARWIG_PLIST"));
        // Idempotent: create and add are guarded.
        assert!(s.contains("if ! dscl . -read \"/Groups/$GROUP\""));
        assert!(s.contains("if ! dseditgroup -o checkmember"));
    }

    #[test]
    fn the_boot_script_carries_its_version_and_an_older_one_is_named() {
        let b = plan().boot_script();
        assert_eq!(
            b.lines().nth(1),
            Some(format!("# earwig ChmodBPF version {BOOT_SCRIPT_VERSION}").as_str())
        );
        let dir = std::env::temp_dir().join(format!("earwig-boot-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("ChmodBPF");
        assert!(!boot_script_current_at(&p));
        std::fs::write(&p, &b).unwrap();
        assert!(boot_script_current_at(&p));
        // 0.1.0's script had no version line.
        std::fs::write(
            &p,
            b.replace(
                &format!("# earwig ChmodBPF version {BOOT_SCRIPT_VERSION}\n"),
                "",
            ),
        )
        .unwrap();
        assert!(!boot_script_current_at(&p));
        let _ = std::fs::remove_dir_all(&dir);
        let mut f = facts();
        f.bpf_readable = true;
        f.boot_script_installed = true;
        f.plist_installed = true;
        let s = assess(&f);
        assert_eq!(s.state, InstallState::Ready);
        assert!(
            s.summary.contains("set up by an older earwig"),
            "{}",
            s.summary
        );
        assert!(s.next_step.unwrap().contains("earwig install"));
        f.boot_script_current = true;
        let s = assess(&f);
        assert!(!s.summary.contains("older"));
        assert!(s.next_step.is_none());
        // A status from 0.1.0 (no such field) reads as not current.
        let old: InstallFacts = serde_json::from_str(r#"{"user":"a","group_gid":null,"user_in_group":false,"process_in_group":false,"boot_script_installed":true,"plist_installed":true,"daemon_loaded":true,"wireshark_chmodbpf":false,"devices_group_readable":true,"bpf_readable":true}"#).unwrap();
        assert!(!old.boot_script_current);
    }

    #[test]
    fn boot_script_grants_group_read_only() {
        let b = plan().boot_script();
        assert!(b.contains("chgrp access_bpf /dev/bpf*"));
        assert!(b.contains("chmod g+r /dev/bpf*"));
        assert!(!b.contains("g+rw"));
        assert!(b.contains("debug.bpf_maxdevices"));
    }

    #[test]
    fn plist_names_the_label_and_script() {
        let p = plan().plist();
        assert!(p.contains(&format!("<string>{LABEL}</string>")));
        assert!(p.contains(&format!("<string>{BOOT_SCRIPT}</string>")));
        assert!(p.contains("<key>RunAtLoad</key>\n\t<true/>"));
        assert_eq!(PLIST, format!("/Library/LaunchDaemons/{LABEL}.plist"));
    }

    #[test]
    fn uninstall_reverses_install_and_spares_wireshark() {
        let u = uninstall_script();
        assert!(u.contains("launchctl bootout \"system/$LABEL\""));
        assert!(u.contains("rm -f \"$PLIST\""));
        assert!(u.contains("dseditgroup -q -o edit -d \"$u\""));
        assert!(u.contains("if [ -f \"$WIRESHARK_PLIST\" ]"));
        assert!(u.contains("[ -f \"$DIR/created-group\" ]"));
        assert!(u.contains("rm -rf \"$DIR\""));
    }

    /// Run the generated scripts through `sh -n`, `shellcheck` (when
    /// installed) and the plist through `plutil -lint`. Nothing is
    /// executed.
    #[test]
    #[cfg(target_os = "macos")]
    fn generated_files_pass_syntax_checks() {
        use std::process::Command;
        let dir = std::env::temp_dir().join(format!("earwig-install-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = plan();
        let files = [
            ("install.sh", p.install_script()),
            ("uninstall.sh", uninstall_script()),
            ("boot.sh", p.boot_script()),
            ("job.plist", p.plist()),
        ];
        for (name, text) in &files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        for name in ["install.sh", "uninstall.sh", "boot.sh"] {
            let st = Command::new("/bin/sh")
                .arg("-n")
                .arg(dir.join(name))
                .status()
                .unwrap();
            assert!(st.success(), "sh -n {name}");
            for sc in ["/opt/homebrew/bin/shellcheck", "/usr/local/bin/shellcheck"] {
                if std::path::Path::new(sc).exists() {
                    let out = Command::new(sc)
                        .args(["-s", "sh"])
                        .arg(dir.join(name))
                        .output()
                        .unwrap();
                    assert!(
                        out.status.success(),
                        "shellcheck {name}:\n{}",
                        String::from_utf8_lossy(&out.stdout)
                    );
                    break;
                }
            }
        }
        let out = Command::new("/usr/bin/plutil")
            .arg("-lint")
            .arg(dir.join("job.plist"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn facts() -> InstallFacts {
        InstallFacts {
            user: "alice".into(),
            ..Default::default()
        }
    }

    #[test]
    fn assess_each_state() {
        let f = facts();
        let s = assess(&f);
        assert_eq!(s.state, InstallState::NotInstalled);
        assert!(s.next_step.unwrap().contains("earwig install"));

        let mut f = facts();
        f.bpf_readable = true;
        f.wireshark_chmodbpf = true;
        let s = assess(&f);
        assert_eq!(s.state, InstallState::Ready);
        assert!(s.summary.contains("Wireshark"));

        let mut f = facts();
        f.group_gid = Some(501);
        f.user_in_group = true;
        f.boot_script_installed = true;
        f.plist_installed = true;
        f.daemon_loaded = true;
        f.devices_group_readable = true;
        let s = assess(&f);
        assert_eq!(s.state, InstallState::NeedsRelogin);
        assert!(s.next_step.unwrap().contains("log out"));

        f.devices_group_readable = false;
        let s = assess(&f);
        assert_eq!(s.state, InstallState::Partial);
        assert!(s.summary.contains("/dev/bpf* readable"), "{}", s.summary);

        let mut f = facts();
        f.group_gid = Some(501);
        f.plist_installed = true;
        let s = assess(&f);
        assert_eq!(s.state, InstallState::Partial);
        assert!(s.summary.contains("alice in the access_bpf group"));
        assert!(s.summary.contains("the boot script"));
        assert!(s.summary.contains("not loaded"));

        let mut f = facts();
        f.group_gid = Some(501);
        f.wireshark_chmodbpf = true;
        let s = assess(&f);
        assert_eq!(s.state, InstallState::NotInstalled);
        assert!(s.summary.contains("Wireshark"));
    }
}
