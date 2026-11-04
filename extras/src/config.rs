//! `~/.ermine/extras.toml` (in `$ERMINE_DIR` when set). Every key has a default and a
//! missing file is the defaults; unknown keys are an error so a typo does not pass silently.

use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub github: Github,
    pub repos: Repos,
    pub terminal: Terminal,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Github {
    /// `github.com`, or a GitHub Enterprise host.
    pub host: String,
}

impl Default for Github {
    fn default() -> Self {
        Self {
            host: "github.com".into(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Repos {
    /// Directories searched for local clones.
    pub roots: Vec<String>,
    /// Where `:term` clones a missing repository (default: the first root).
    pub clone_root: Option<String>,
}

impl Default for Repos {
    fn default() -> Self {
        Self {
            roots: vec!["~/source".into()],
            clone_root: None,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Terminal {
    /// A command line with `{dir}`; empty or absent means plyterm.
    pub command: Option<String>,
}

impl Config {
    pub fn parse(text: &str) -> Result<Config, String> {
        toml::from_str(text).map_err(|e| e.to_string())
    }

    /// The file at `path`, or the defaults when it does not exist.
    pub fn load(path: &Path) -> Result<Config, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn roots(&self, home: &Path) -> Vec<PathBuf> {
        self.repos
            .roots
            .iter()
            .map(|r| expand_tilde(r, home))
            .collect()
    }

    pub fn clone_root(&self, home: &Path) -> PathBuf {
        match &self.repos.clone_root {
            Some(r) => expand_tilde(r, home),
            None => self
                .roots(home)
                .into_iter()
                .next()
                .unwrap_or_else(|| home.join("source")),
        }
    }

    /// The terminal command, `None` for the plyterm default.
    pub fn terminal_command(&self) -> Option<&str> {
        self.terminal
            .command
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
    }
}

/// `~` and `~/rest` against `home`; anything else as it is.
pub fn expand_tilde(path: &str, home: &Path) -> PathBuf {
    if path == "~" {
        home.to_path_buf()
    } else if let Some(rest) = path.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults() {
        let home = Path::new("/home/u");
        let c = Config::parse("").unwrap();
        assert_eq!(c, Config::default());
        assert_eq!(c.github.host, "github.com");
        assert_eq!(c.roots(home), vec![PathBuf::from("/home/u/source")]);
        assert_eq!(c.clone_root(home), PathBuf::from("/home/u/source"));
        assert_eq!(c.terminal_command(), None);
        let missing = Config::load(Path::new("/nonexistent/extras.toml")).unwrap();
        assert_eq!(missing, Config::default());
    }

    #[test]
    fn values() {
        let home = Path::new("/home/u");
        let c = Config::parse(
            r#"
            [github]
            host = "git.corp.example"
            [repos]
            roots = ["~/work", "/srv/src", "~"]
            [terminal]
            command = "open -na Ghostty.app --args --working-directory={dir}"
            "#,
        )
        .unwrap();
        assert_eq!(c.github.host, "git.corp.example");
        assert_eq!(
            c.roots(home),
            vec![
                PathBuf::from("/home/u/work"),
                PathBuf::from("/srv/src"),
                PathBuf::from("/home/u"),
            ]
        );
        assert_eq!(c.clone_root(home), PathBuf::from("/home/u/work"));
        assert!(c.terminal_command().unwrap().ends_with("{dir}"));
        let c = Config::parse("[repos]\nclone_root = \"~/clones\"\n").unwrap();
        assert_eq!(c.roots(home), vec![PathBuf::from("/home/u/source")]);
        assert_eq!(c.clone_root(home), PathBuf::from("/home/u/clones"));
        let c = Config::parse("[repos]\nroots = []\n[terminal]\ncommand = \"  \"\n").unwrap();
        assert_eq!(c.clone_root(home), PathBuf::from("/home/u/source"));
        assert_eq!(c.terminal_command(), None);
    }

    #[test]
    fn tilde() {
        let home = Path::new("/home/u");
        assert_eq!(expand_tilde("~", home), PathBuf::from("/home/u"));
        assert_eq!(expand_tilde("~/a/b", home), PathBuf::from("/home/u/a/b"));
        assert_eq!(expand_tilde("~other/a", home), PathBuf::from("~other/a"));
        assert_eq!(expand_tilde("/abs", home), PathBuf::from("/abs"));
        assert_eq!(expand_tilde("rel/~", home), PathBuf::from("rel/~"));
    }

    /// The starter `extras.toml` Ermine writes (`ermine_core::config::EXTRAS_TEMPLATE`)
    /// is the defaults as written, and every line of it, uncommented, still is.
    #[test]
    fn ermine_writes_the_defaults() {
        let template = ermine_core::config::EXTRAS_TEMPLATE;
        assert_eq!(Config::parse(template), Ok(Config::default()));
        let uncommented: String = template
            .lines()
            .filter_map(|l| l.strip_prefix("# "))
            .filter(|l| l.starts_with('[') || l.split_once(" = ").is_some())
            .map(|l| format!("{l}\n"))
            .collect();
        assert!(
            uncommented.contains("[terminal]\ncommand = "),
            "{uncommented}"
        );
        let c = Config::parse(&uncommented).unwrap();
        let home = Path::new("/home/u");
        let d = Config::default();
        assert_eq!(c.github, d.github);
        assert_eq!(c.roots(home), d.roots(home));
        assert_eq!(c.clone_root(home), d.clone_root(home));
        assert_eq!(c.terminal_command(), d.terminal_command());
    }

    #[test]
    fn typos_are_errors() {
        assert!(Config::parse("[github]\nhots = \"x\"\n").is_err());
        assert!(Config::parse("[repo]\nroots = []\n").is_err());
        assert!(Config::parse("[repos]\nroots = \"~/source\"\n").is_err());
    }
}
