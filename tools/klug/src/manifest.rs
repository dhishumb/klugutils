//! klug.toml: the tenants, their pins and what each one installs.

use std::collections::BTreeMap;
use std::path::{Component, Path};

use serde::Deserialize;

use crate::util::{Result, tag_version};

/// The privacy grants `klug privacy` knows.
pub const PRIVACY: [&str; 1] = ["accessibility"];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub klug: Klug,
    #[serde(default)]
    pub tenant: BTreeMap<String, Tenant>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Klug {
    /// The shared signing identity (phase 3).
    pub identity: Option<String>,
    /// Tenants developed here rather than mirrored (phase 6; read by the hook).
    #[serde(default)]
    pub moved: Vec<String>,
    /// Ties in the install order are broken by this list.
    #[serde(default)]
    pub order: Vec<String>,
    /// Surface no single tenant owns (snapshot as tenant `shared`).
    #[serde(default)]
    pub config: Vec<String>,
    /// Where `.app` bundles go: the first writable one (default
    /// `/Applications`, then `~/Applications`). The choice is recorded.
    pub app_dirs: Option<Vec<String>>,
    /// Per-product signing identities from before the one certificate that
    /// no tenant's `old_identity` names (`klug identity show | retire`).
    #[serde(default)]
    pub old_identities: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tenant {
    pub upstream: String,
    pub tag: String,
    #[serde(default)]
    pub binaries: Vec<String>,
    pub version: Vec<String>,
    pub install: Vec<String>,
    pub upgrade: Option<Vec<String>>,
    pub build_dirs: Option<Vec<String>>,
    /// Stale files an installer can leave besides `<bin>.prev`,
    /// `.<bin>.prev`, `<app>.prev` and `.<app>.prev` (`klug check`).
    #[serde(default)]
    pub leftovers: Vec<String>,
    /// Files its installer converts into another, as [old, new] names in
    /// its folder (Ply 3.x turns 2.x's plaintext `state.redb` into the
    /// encrypted `state.db`): verify expects the old one gone once the new
    /// one is there, after klug ran the installer.
    #[serde(default)]
    pub converted: Vec<(String, String)>,
    pub old_identity: Option<String>,
    #[serde(default)]
    pub keychain: Vec<(String, String)>,
    /// Services whose every generic-password account is this product's
    /// (Pluck's Secrets, service `Pluck`): `klug update` grants them too.
    #[serde(default)]
    pub keychain_services: Vec<String>,
    /// Creators (four-character codes) of internet passwords this product
    /// saves (Ermine's logins, `ErMn`).
    #[serde(default)]
    pub keychain_internet_creators: Vec<String>,
    #[serde(default)]
    pub agents: Vec<String>,
    /// macOS privacy grants its daemon needs (`accessibility`): `klug
    /// privacy` checks and repairs them (docs/plans/grant-once.md). Needs
    /// `privacy_id`, `privacy_ask`, `daemon` and an agent.
    #[serde(default)]
    pub privacy: Vec<String>,
    /// The client macOS keeps the grant under: the code-signing identifier
    /// (a bundle id for an app). `tccutil reset` is only ever run with it.
    pub privacy_id: Option<String>,
    /// The product's own read-only question to its running daemon; its
    /// output names `Accessibility granted` or `NOT granted` (`trusted`
    /// counts too) and may give `pid N`.
    #[serde(default)]
    pub privacy_ask: Vec<String>,
    /// The daemon's executable: its pid (`ps`), and what Settings lists.
    pub daemon: Option<String>,
    /// The daemon's executable in the layout before `daemon` (Tatami up to
    /// 1.9: the bare `~/.local/bin/tatamid`, before Tatami.app). `klug
    /// privacy` and `doctor` check it while `daemon` is not there, so a Mac
    /// that has not upgraded yet is still checked; and once the daemon is
    /// an app, the bare binary its installer kept beside this path
    /// (`.<name>.prev`) says System Settings may still list it.
    pub old_daemon: Option<String>,
    /// Its log files: `klug doctor` counts the errors since boot; for a
    /// `privacy` product whose answer names no grant, the last line about
    /// it is shown as a hint.
    #[serde(default)]
    pub logs: Vec<String>,
    #[serde(default)]
    pub systemd: Vec<String>,
    #[serde(default)]
    pub sockets: Vec<String>,
    #[serde(default)]
    pub config: Vec<String>,
    #[serde(default)]
    pub apps: Vec<String>,
    #[serde(default)]
    pub platforms: Vec<String>,
    /// Whether a machine that never chose (no registry row for it) has it
    /// selected on its platforms. False: only where named (`./klug setup
    /// <t>`, `klug select <t>`, the new-machine question); a new product
    /// can then never break the update of the others (Earwig, 2026-12-19).
    #[serde(default = "yes")]
    pub default_selected: bool,
    /// Paths under `/Library` a product's own administrator step leaves
    /// (Earwig's `earwig install` script, run with sudo by the last phase
    /// of setup/update or by `klug admin earwig`). Snapshot and verify
    /// record whether each exists, nothing more; klug itself never writes
    /// them.
    #[serde(default)]
    pub system: Vec<String>,
    #[serde(default)]
    pub requires: BTreeMap<String, String>,
    /// What its build or its run needs of the system, per OS: checked at
    /// the start of setup, update and install before anything is built
    /// (src/precheck.rs), and by `klug check`. klug never installs one.
    #[serde(default)]
    pub needs: Vec<Need>,
}

/// One system prerequisite of a product ([`Tenant::needs`]): there when
/// any of its checks passes (`pkg-config --exists`, a command on the
/// installers' PATH, a file); missing, it names the package for the
/// machine's package manager.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Need {
    /// `linux` or `macos`.
    pub os: String,
    /// What it is and what for, for the line that says it is missing.
    pub what: String,
    pub pkg_config: Option<String>,
    #[serde(default)]
    pub commands: Vec<String>,
    /// Absolute (or `~/`) paths, any of which will do.
    #[serde(default)]
    pub files: Vec<String>,
    /// Its package for pacman (Arch), apt (Debian, Ubuntu), dnf (Fedora).
    pub pacman: Option<String>,
    pub apt: Option<String>,
    pub dnf: Option<String>,
}

fn yes() -> bool {
    true
}

impl Tenant {
    /// The pinned version: tag `v3.5.1` pins `3.5.1`.
    pub fn pin(&self) -> &str {
        tag_version(&self.tag)
    }

    /// The command for an installed tenant (`upgrade`, else `install`).
    pub fn command(&self, installed: bool) -> &[String] {
        match (&self.upgrade, installed) {
            (Some(up), true) => up,
            _ => &self.install,
        }
    }

    pub fn build_dirs(&self) -> Vec<String> {
        self.build_dirs
            .clone()
            .unwrap_or_else(|| vec!["target".to_string()])
    }

    /// Its `system` paths on this OS: those under `/Library/` on macOS,
    /// those under `/usr/local/lib/` on Linux (Earwig's capture helper).
    pub fn system_here(&self, os: &str) -> Vec<&String> {
        let root = if os == "macos" {
            "/Library/"
        } else {
            "/usr/local/lib/"
        };
        self.system.iter().filter(|p| p.starts_with(root)).collect()
    }

    /// Whether it owns any Keychain item klug can grant a new build.
    pub fn has_keychain_items(&self) -> bool {
        !self.keychain.is_empty()
            || !self.keychain_services.is_empty()
            || !self.keychain_internet_creators.is_empty()
    }

    /// Whether this OS (`macos`, `linux`) is one of its platforms; no list
    /// means every platform.
    pub fn allowed_on(&self, os: &str) -> bool {
        self.platforms.is_empty() || self.platforms.iter().any(|p| p == os)
    }

    /// Whether it is selected on a machine that never chose: one of its
    /// platforms, and `default_selected` (true unless klug.toml says not).
    pub fn selected_by_default(&self, os: &str) -> bool {
        self.allowed_on(os) && self.default_selected
    }

    /// Whether it is selected here, from the registry's answer (None: this
    /// machine never chose). Never where it is not for this OS.
    pub fn selected_here(&self, os: &str, chosen: Option<bool>) -> bool {
        self.allowed_on(os) && chosen.unwrap_or_else(|| self.selected_by_default(os))
    }
}

impl Manifest {
    pub fn load(repo: &Path) -> Result<Manifest> {
        let path = repo.join("klug.toml");
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Manifest> {
        let m: Manifest = toml::from_str(text).map_err(|e| format!("klug.toml: {e}"))?;
        m.check()?;
        Ok(m)
    }

    fn check(&self) -> Result<()> {
        for (name, t) in &self.tenant {
            if t.version.is_empty() || t.install.is_empty() {
                return Err(format!(
                    "klug.toml: tenant {name} needs `version` and `install`"
                ));
            }
            if t.upgrade.as_ref().is_some_and(|c| c.is_empty()) {
                return Err(format!("klug.toml: tenant {name} has an empty `upgrade`"));
            }
            if let Some(c) = t
                .keychain_internet_creators
                .iter()
                .find(|c| c.len() != 4 || !c.is_ascii())
            {
                return Err(format!(
                    "klug.toml: {name} keychain_internet_creators entry {c:?} must be four ASCII characters"
                ));
            }
            if let Some(p) = t.privacy.iter().find(|p| !PRIVACY.contains(&p.as_str())) {
                return Err(format!(
                    "klug.toml: {name} privacy entry {p:?} is not one of {PRIVACY:?}"
                ));
            }
            if !t.privacy.is_empty() {
                let id = t.privacy_id.as_deref().unwrap_or("");
                crate::probe::tcc_reset_args("Accessibility", id)
                    .map_err(|e| format!("klug.toml: {name} privacy_id: {e}"))?;
                if t.privacy_ask.is_empty() || t.daemon.is_none() || t.agents.is_empty() {
                    return Err(format!(
                        "klug.toml: {name} has `privacy` but no `privacy_ask`, `daemon` or `agents`"
                    ));
                }
            }
            for dep in t.requires.keys() {
                if !self.tenant.contains_key(dep) {
                    return Err(format!(
                        "klug.toml: {name} requires {dep}, which is not a tenant"
                    ));
                }
            }
            if let Some(p) = t.system.iter().find(|p| {
                let own = format!("/usr/local/lib/{name}/");
                !(p.starts_with("/Library/") || p.starts_with(&own))
                    || p.split('/').any(|c| c == "..")
            }) {
                return Err(format!(
                    "klug.toml: {name} system entry {p:?} must be a path under /Library/ (macOS) or /usr/local/lib/{name}/ (Linux)"
                ));
            }
            for d in t.build_dirs() {
                let p = Path::new(&d);
                let inside =
                    !d.is_empty() && p.components().all(|c| matches!(c, Component::Normal(_)));
                if !inside {
                    return Err(format!(
                        "klug.toml: {name} build_dirs entry {d:?} must be a path inside products/{name}"
                    ));
                }
            }
        }
        for name in &self.klug.order {
            if !self.tenant.contains_key(name) {
                return Err(format!(
                    "klug.toml: order names {name}, which is not a tenant"
                ));
            }
        }
        Ok(())
    }

    /// The one signing identity (`[klug] identity`, default
    /// `klugutils-codesign`).
    pub fn identity(&self) -> String {
        self.klug
            .identity
            .clone()
            .unwrap_or_else(|| "klugutils-codesign".to_string())
    }

    /// The candidate app folders, in order.
    pub fn app_dirs(&self) -> Vec<String> {
        self.klug
            .app_dirs
            .clone()
            .unwrap_or_else(|| vec!["/Applications".to_string(), "~/Applications".to_string()])
    }

    /// Every old per-product identity klug.toml knows: each tenant's
    /// `old_identity`, then `[klug] old_identities`, without repeats.
    pub fn old_identities(&self) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        let names = self.names();
        let tenants = names
            .iter()
            .filter_map(|n| self.tenant[n].old_identity.clone());
        for id in tenants.chain(self.klug.old_identities.iter().cloned()) {
            if !v.contains(&id) {
                v.push(id);
            }
        }
        v
    }

    /// Every tenant, in `order` (then by name).
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.tenant.keys().cloned().collect();
        names.sort_by_key(|n| (self.rank(n), n.clone()));
        names
    }

    /// A tenant's place in `order` (unlisted ones go last).
    pub fn rank(&self, name: &str) -> usize {
        self.klug
            .order
            .iter()
            .position(|n| n == name)
            .unwrap_or(usize::MAX)
    }

    pub fn get(&self, name: &str) -> Result<&Tenant> {
        self.tenant
            .get(name)
            .ok_or_else(|| format!("no tenant {name} in klug.toml"))
    }
}

/// Replaces `tag = "..."` in `[tenant.<name>]`, keeping everything else
/// (comments, order) as it was.
pub fn set_tag(text: &str, name: &str, tag: &str) -> Result<String> {
    let header = format!("[tenant.{name}]");
    let mut out = String::with_capacity(text.len());
    let mut in_section = false;
    let mut done = false;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_section = trimmed == header;
        }
        let key = trimmed.split('=').next().unwrap_or("").trim();
        if in_section && !done && key == "tag" {
            let nl = if line.ends_with('\n') { "\n" } else { "" };
            out.push_str(&format!("tag = \"{tag}\"{nl}"));
            done = true;
        } else {
            out.push_str(line);
        }
    }
    if done {
        Ok(out)
    } else {
        Err(format!("klug.toml has no tag line in [tenant.{name}]"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_repo_manifest_parses() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let m = Manifest::load(&path).unwrap();
        assert_eq!(
            m.names(),
            [
                "ply", "kludge", "issei", "tatami", "ermine", "yoink", "pluck", "earwig"
            ]
        );
        // The seven are selected by default where they run; Earwig only
        // where named, and only on macOS.
        for n in [
            "ply", "kludge", "issei", "tatami", "ermine", "yoink", "pluck",
        ] {
            assert!(m.get(n).unwrap().selected_by_default("macos"), "{n}");
        }
        let earwig = m.get("earwig").unwrap();
        assert!(!earwig.default_selected);
        assert!(earwig.allowed_on("macos") && earwig.allowed_on("linux"));
        assert!(!earwig.selected_by_default("macos") && !earwig.selected_by_default("linux"));
        assert!(earwig.selected_here("macos", Some(true)));
        assert!(!earwig.selected_here("macos", None));
        assert!(earwig.selected_here("linux", Some(true)));
        assert!(!earwig.selected_here("linux", None));
        assert!(!earwig.has_keychain_items() && earwig.privacy.is_empty());
        assert_eq!(earwig.binaries, ["~/.local/bin/earwig"]);
        assert_eq!(
            earwig.system,
            [
                "/Library/LaunchDaemons/local.earwig.ChmodBPF.plist",
                "/Library/Application Support/earwig/ChmodBPF",
                "/usr/local/lib/earwig/earwig-capture",
                "/usr/local/lib/earwig/helper-version",
            ]
        );
        // Each OS records its own.
        assert_eq!(
            earwig.system_here("macos"),
            [
                "/Library/LaunchDaemons/local.earwig.ChmodBPF.plist",
                "/Library/Application Support/earwig/ChmodBPF",
            ]
        );
        assert_eq!(
            earwig.system_here("linux"),
            [
                "/usr/local/lib/earwig/earwig-capture",
                "/usr/local/lib/earwig/helper-version",
            ]
        );
        assert!(earwig.config.iter().any(|c| c == "$KLUG_HOME/data/earwig"));
        // Every product klug knows is one of klug-paths'.
        for n in m.names() {
            assert!(crate::layout::product(&n).is_some(), "{n}");
        }
        assert!(m.klug.moved.contains(&"earwig".to_string()));
        // The pins move with every release; each is a plain x.y.z.
        for n in m.names() {
            assert!(
                crate::util::parse_version(m.get(&n).unwrap().pin()).is_some(),
                "{n}"
            );
        }
        // Both layouts are named, so snapshot and verify work before and
        // after `klug migrate`.
        let ply = m.get("ply").unwrap();
        assert!(ply.config.iter().any(|c| c == "~/.ply"));
        assert!(ply.config.iter().any(|c| c == "$KLUG_HOME/data/ply"));
        assert_eq!(ply.apps, ["$APP_DIR/Plyterm.app"]);
        assert_eq!(m.app_dirs(), ["/Applications", "~/Applications"]);
        assert!(m.old_identities().contains(&"hoarder-codesign".to_string()));
        // Tatami is the X11 window manager on Linux since 1.6.0.
        let tatami = m.get("tatami").unwrap();
        assert!(tatami.allowed_on("macos") && tatami.allowed_on("linux"));
        assert_eq!(m.get("ermine").unwrap().build_dirs(), ["target", "bundle"]);
        assert_eq!(m.get("issei").unwrap().build_dirs(), ["target"]);
        // Pluck's Secrets and Ermine's logins are granted with the db-keys.
        assert_eq!(m.get("pluck").unwrap().keychain_services, ["Pluck"]);
        assert_eq!(
            m.get("ermine").unwrap().keychain_internet_creators,
            ["ErMn"]
        );
        assert!(!m.get("tatami").unwrap().has_keychain_items());
        // Linux: Ply's and Kludge's sockets are in the session's runtime
        // folder; Pluck runs as a systemd user unit.
        assert!(ply.sockets.iter().any(|s| s == "$XDG_RUNTIME_DIR/ply/sock"));
        assert!(
            m.get("kludge")
                .unwrap()
                .sockets
                .iter()
                .any(|s| s == "$XDG_RUNTIME_DIR/kludge/server.sock")
        );
        assert_eq!(m.get("pluck").unwrap().systemd, ["pluck.service"]);
        assert_eq!(
            ply.converted,
            [("state.redb".to_string(), "state.db".to_string())]
        );
        for n in ["ply", "kludge", "issei", "ermine", "yoink", "pluck"] {
            assert!(m.get(n).unwrap().allowed_on("linux"), "{n}");
        }
        assert!(m.get("ply").unwrap().has_keychain_items());
        // The two products macOS asks Accessibility of (grant-once.md).
        let private: Vec<String> = m
            .names()
            .into_iter()
            .filter(|n| !m.get(n).unwrap().privacy.is_empty())
            .collect();
        assert_eq!(private, ["tatami", "pluck"]);
        assert_eq!(tatami.privacy_id.as_deref(), Some("com.vgupta.tatami"));
        // Tatami 1.10.0 on macOS: the daemon is Tatami.app's executable, and
        // the bare binary of before is still recognised.
        assert_eq!(tatami.apps, ["$APP_DIR/Tatami.app"]);
        assert_eq!(
            tatami.daemon.as_deref(),
            Some("$APP_DIR/Tatami.app/Contents/MacOS/tatamid")
        );
        assert_eq!(tatami.old_daemon.as_deref(), Some("~/.local/bin/tatamid"));
        assert_eq!(
            tatami.binaries,
            ["~/.local/bin/tatami", "~/.local/bin/tatamid"]
        );
        assert_eq!(
            m.get("pluck").unwrap().privacy_id.as_deref(),
            Some("com.dhishumb.pluck")
        );
    }

    #[test]
    fn rejects_unknown_fields_and_bad_paths() {
        let base = "[klug]\n[tenant.a]\nupstream='u'\ntag='v1.0.0'\nversion=['a']\ninstall=['x']\n";
        assert!(Manifest::parse(base).is_ok());
        assert!(Manifest::parse(&format!("{base}after=['x']\n")).is_err());
        assert!(Manifest::parse(&format!("{base}build_dirs=['../x']\n")).is_err());
        assert!(Manifest::parse(&format!("{base}requires={{b='>=1.0.0'}}\n")).is_err());
        assert!(Manifest::parse(&format!("{base}keychain_internet_creators=['ErMn']\n")).is_ok());
        assert!(Manifest::parse(&format!("{base}keychain_internet_creators=['Er']\n")).is_err());
        // `system` is only ever under /Library (macOS) or the tenant's own
        // /usr/local/lib/<t>/ (Linux).
        for good in ["/Library/LaunchDaemons/x.plist", "/usr/local/lib/a/helper"] {
            assert!(
                Manifest::parse(&format!("{base}system=['{good}']\n")).is_ok(),
                "{good}"
            );
        }
        for bad in [
            "~/x",
            "/etc/x",
            "/Library/../etc/x",
            "Library/x",
            "/usr/local/lib/b/helper",
            "/usr/local/lib/a/../../bin/x",
            "/usr/local/lib/x",
        ] {
            assert!(
                Manifest::parse(&format!("{base}system=['{bad}']\n")).is_err(),
                "{bad}"
            );
        }
        // default_selected: true unless said.
        let m = Manifest::parse(base).unwrap();
        assert!(m.get("a").unwrap().default_selected);
        let m = Manifest::parse(&format!("{base}default_selected=false\n")).unwrap();
        assert!(!m.get("a").unwrap().selected_by_default("macos"));
    }

    #[test]
    fn privacy_needs_its_own_identifier_a_question_a_daemon_and_an_agent() {
        let base = "[klug]\n[tenant.a]\nupstream='u'\ntag='v1.0.0'\nversion=['a']\ninstall=['x']\n";
        let full = "privacy=['accessibility']\nprivacy_id='dev.test.a'\nprivacy_ask=['a','ping']\ndaemon='~/bin/ad'\nagents=['dev.test.a']\n";
        assert!(Manifest::parse(&format!("{base}{full}")).is_ok());
        assert!(
            Manifest::parse(&format!(
                "{base}{}",
                full.replace("'accessibility'", "'camera'")
            ))
            .is_err()
        );
        // A reset is only ever for one product: no bare or empty identifier.
        for bad in ["''", "'a'", "'-all'", "'dev test.a'"] {
            let text = format!(
                "{base}{}",
                full.replace("privacy_id='dev.test.a'", &format!("privacy_id={bad}"))
            );
            assert!(Manifest::parse(&text).is_err(), "{bad}");
        }
        let no_id = full.replace("privacy_id='dev.test.a'\n", "");
        assert!(Manifest::parse(&format!("{base}{no_id}")).is_err());
        let no_ask = full.replace("privacy_ask=['a','ping']\n", "");
        assert!(Manifest::parse(&format!("{base}{no_ask}")).is_err());
        let no_agent = full.replace("agents=['dev.test.a']\n", "");
        assert!(Manifest::parse(&format!("{base}{no_agent}")).is_err());
    }

    #[test]
    fn set_tag_touches_one_line() {
        let text = "[tenant.a]\ntag = \"v1.0.0\" # pin\n\n[tenant.b]\ntag = \"v1.0.0\"\n";
        let out = set_tag(text, "b", "v1.1.0").unwrap();
        assert_eq!(
            out,
            "[tenant.a]\ntag = \"v1.0.0\" # pin\n\n[tenant.b]\ntag = \"v1.1.0\"\n"
        );
        assert!(set_tag(text, "c", "v1").is_err());
    }
}
