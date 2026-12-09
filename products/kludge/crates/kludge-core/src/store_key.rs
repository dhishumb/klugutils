//! What `main` installs for the store's key (7.0): the platform provider
//! (`kludge_storage::key::platform_provider` - the Keychain; a debug
//! build's `KLUDGE_TEST_DB_KEY` first), the older-server check a
//! plaintext store's migration asks, and the fatal hook that turns a
//! refusal line (`KEYCHAIN_UNAVAILABLE`, `OLDER_SERVER_RUNNING`,
//! `KEY_MISSING`, `KEY_WRONG`) into that one stderr line and exit 1.
//!
//! Test binaries never call this, so they keep the storage crate's
//! default (the fixed test key in debug builds) and never reach the
//! Keychain.

use kludge_storage::key;

/// Install the provider and the hooks. `fatal_exits` is false for the
/// shell-completion helper (`__complete`), which must stay silent.
///
/// 7.1: the prompt policy too (`key::interaction_policy`): the daemon
/// (`daemon`) and a caller with neither stdin nor stderr on a terminal
/// read the Keychain with the UI off, bounded, and refuse with
/// `KEY_NEEDS_PROMPT` rather than wait; a terminal caller may prompt.
/// `handed` is the key the daemon's parent passed over `--key-fd`
/// (`key_handoff`), answered for its account ahead of the Keychain.
pub fn install(fatal_exits: bool, daemon: bool, handed: Option<(String, kludge_storage::DbKey)>) {
    use std::io::IsTerminal;
    key::set_interaction(key::interaction_policy(
        daemon,
        std::io::stdin().is_terminal(),
        std::io::stderr().is_terminal(),
    ));
    let platform = key::platform_provider();
    match handed {
        Some((account, k)) => key::install_provider(std::sync::Arc::new(key::HandedKey::new(
            account, k, platform,
        ))),
        None => key::install_provider(platform),
    }
    key::install_older_server_check(crate::server::older_server_version);
    if fatal_exits {
        key::install_fatal(refuse);
    }
}

/// Where the platform provider [`install`] puts in place keeps
/// `account`'s key (`Keychain dev.dhishumb.kludge/<account>`, `Secret
/// Service ...`, a debug build's `test key`): a name only, nothing is
/// read. The daemon's log line when a handed key is not used names it.
#[cfg(unix)]
pub(crate) fn platform_name(account: &str) -> String {
    key::platform_provider().describe(account)
}

#[cfg(test)]
mod tests {
    /// No test reaches the Keychain: only `main` (through this module)
    /// installs the platform provider - test binaries keep the debug
    /// test key - and every file that runs a kludge binary hands it the
    /// test key (`KLUDGE_TEST_DB_KEY`, `key::TEST_KEY_ENV`).
    #[test]
    fn only_main_installs_the_keychain_and_spawned_binaries_get_the_test_key() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut files = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "rs")
                    && p.components().any(|c| c.as_os_str() == "src")
                {
                    files.push(p);
                }
            }
        }
        assert!(files.len() > 100, "found {} files", files.len());
        let mut bad = Vec::new();
        for f in &files {
            let text = std::fs::read_to_string(f).unwrap();
            let rel = f.strip_prefix(&root).unwrap().display().to_string();
            let code: Vec<&str> = text
                .lines()
                .map(|l| l.split("//").next().unwrap_or(""))
                .collect();
            let installs = code
                .iter()
                .any(|l| l.contains("platform_provider()") || l.contains("install_provider("));
            if installs
                && rel != "kludge-core/src/store_key.rs"
                && rel != "kludge-storage/src/key.rs"
            {
                bad.push(format!("{rel}: installs a key provider"));
            }
            let spawns_kludge = text.contains("Command::new")
                && code.iter().any(|l| {
                    l.contains("target/release/kludge")
                        || l.contains("target/debug/kludge")
                        || l.contains("CARGO_BIN_EXE_kludge")
                        || l.contains("KLUDGE_PROBE_BIN")
                });
            if spawns_kludge && !text.contains("TEST_KEY_ENV") {
                bad.push(format!("{rel}: runs a kludge binary without the test key"));
            }
            // A spawned binary is no test process: an inherited
            // $DHISHUMB_RECOVERY_PUB would seal its scratch store to the
            // owner's real recipient.
            if spawns_kludge
                && !text.contains("env_remove(kludge_storage::recovery::RECOVERY_PUB_ENV)")
            {
                bad.push(format!(
                    "{rel}: runs a kludge binary without removing $DHISHUMB_RECOVERY_PUB"
                ));
            }
        }
        assert!(bad.is_empty(), "{bad:#?}");
    }
}

fn refuse(line: &str) {
    use std::io::Write;
    let _ = std::io::stdout().flush();
    eprintln!("{line}");
    let _ = std::io::stderr().flush();
    std::process::exit(1);
}
