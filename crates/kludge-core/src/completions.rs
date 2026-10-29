//! Shell completion (`docs/plans/cli-quick-access.md` section 10).
//!
//! `kludge completions zsh|bash|fish` prints a script; each script
//! completes both installed names, `kludge` and `kl` (a symlink to the same
//! binary), by calling the hidden `kludge __complete <word>...`: the words
//! after the program name, the last one the word being completed (empty
//! for a fresh one). It prints one candidate per line, already narrowed to
//! that word (a prefix, any case), and nothing when it has none - the
//! scripts then fall back to file names.
//!
//! What it answers ([`candidates`]):
//!
//! - the first word: the subcommands (`edit_args::DISPATCH_WORDS`, the
//!   areas this build lacks left out) and, under `kl`, the tabs;
//! - an area's verb: its `VERBS` table (`http_cmd`, `notes_cmd`,
//!   `cloud_cmd::quick`, `kg_cmd`) plus the area's older subcommands;
//! - a verb's flags (`-...`): read from that verb's usage line in the same
//!   table, which also says which flags take a value;
//! - live names, read from the store opened read-only
//!   (`SqliteStore::open_read_only`, nothing created or written, never the
//!   network): HTTP request paths (`kludge_tab_http::list_headless`) and
//!   `collection/folder` paths, saved provider entries (`http/providers`;
//!   the Valkey listing is a network read, so not here), note titles and
//!   categories (`kludge_tab_notes::cli::all_notes`), profile names, the
//!   Cloud tab's Valkey connections (plus `profile`), the active profile's
//!   `S3_BUCKETS` / `DYNAMODB_TABLES`, `kg` symbol names
//!   (`Index::symbol`'s exact-then-prefix lookup) and indexed roots
//!   (`--repo`), `--lang` / `--tab` / shell names. An area this build
//!   lacks answers nothing.
//!
//! Measured warm by `cli_out::tests::probe_cli_latency`
//! (`kludge __complete http send a`, target < 50 ms).

use std::cell::OnceCell;
use std::path::PathBuf;
use std::sync::Arc;

use kludge_storage::{KvStore, VectorStore};

use crate::cli_out::{Out, Usage};

/// The shells `completions` writes a script for.
pub(crate) const SHELLS: &[&str] = &["zsh", "bash", "fish"];

/// `kludge completions`' usage.
const USAGE: &str = "kludge completions zsh|bash|fish\n\
     Print the shell's completion script; it completes `kludge` and `kl`\n\
     with subcommands, verbs, flags and live names from the store (request\n\
     paths, note titles, profiles, symbols...). zsh: source <(kludge\n\
     completions zsh) in ~/.zshrc (after compinit); bash: source <(kludge\n\
     completions bash) in ~/.bashrc; fish: kludge completions fish | source\n\
     in ~/.config/fish/config.fish.";

const ZSH: &str = r#"#compdef kludge kl
# kludge / kl completion for zsh: source <(kludge completions zsh)
_kludge() {
  local -a reply
  reply=("${(@f)$(command ${words[1]} __complete "${(@)words[2,CURRENT]}" 2>/dev/null)}")
  reply=(${reply:#})
  if (( ${#reply} )); then
    compadd -U -- "${reply[@]}"
  else
    _files
  fi
}
compdef _kludge kludge kl
"#;

const BASH: &str = r#"# kludge / kl completion for bash: source <(kludge completions bash)
_kludge() {
  local out w
  out=$(command "${COMP_WORDS[0]}" __complete "${COMP_WORDS[@]:1:COMP_CWORD}" 2>/dev/null)
  COMPREPLY=()
  if [[ -z $out ]]; then
    compopt -o default 2>/dev/null
    return 0
  fi
  local IFS=$'\n'
  for w in $out; do
    COMPREPLY+=("$(printf '%q' "$w")")
  done
}
complete -F _kludge kludge kl
"#;

const FISH: &str = r#"# kludge / kl completion for fish: kludge completions fish | source
function __kludge_complete
    set -l words (commandline -opc)
    command $words[1] __complete $words[2..-1] (commandline -ct) 2>/dev/null
end
complete -c kludge -f -a '(__kludge_complete)'
complete -c kl -f -a '(__kludge_complete)'
"#;

/// The completion script for `shell`.
pub(crate) fn script(shell: &str) -> Option<&'static str> {
    match shell {
        "zsh" => Some(ZSH),
        "bash" => Some(BASH),
        "fish" => Some(FISH),
        _ => None,
    }
}

/// `kludge completions <shell>`: the script on stdout; a usage error is
/// exit 2 with the usage on stderr.
pub(crate) fn script_cmd(args: &[String]) -> color_eyre::Result<()> {
    let out = match args {
        [h] if matches!(h.as_str(), "--help" | "-h" | "help") => {
            eprintln!("{USAGE}");
            return Ok(());
        }
        [shell] => match script(shell) {
            Some(s) => Out {
                stdout: s.to_string(),
                ..Out::default()
            },
            None => Out::usage_error(
                USAGE,
                Usage(format!("completions: no script for `{shell}`")),
            ),
        },
        _ => Out::usage_error(USAGE, Usage("completions: name one shell".into())),
    };
    crate::cli_out::exit(out.emit())
}

/// `kludge __complete <word>...`: the candidates, one per line. Never
/// fails: no store, or a store it cannot read, is no live names.
pub(crate) fn complete_cmd(kl: bool, args: &[String]) -> color_eyre::Result<()> {
    use std::io::Write;
    let names = Names::open(kludge_storage::default_db_path());
    let mut out = String::new();
    for c in candidates(&names, kl, args) {
        out.push_str(&c);
        out.push('\n');
    }
    let mut stdout = std::io::stdout().lock();
    let _ = stdout.write_all(out.as_bytes());
    let _ = stdout.flush();
    Ok(())
}

/// The store, opened read-only on the first name a completion needs.
type Opened = (Arc<dyn KvStore>, Arc<dyn VectorStore>);

/// Where live names come from: the store, opened read-only when a
/// completion first needs it (completing a verb opens nothing).
pub(crate) struct Names {
    db: Option<PathBuf>,
    store: OnceCell<Option<Opened>>,
}

impl Names {
    /// Over the database file `db` (not opened yet).
    fn open(db: PathBuf) -> Self {
        Self {
            db: Some(db),
            store: OnceCell::new(),
        }
    }

    /// Over an opened store (tests).
    #[cfg(test)]
    pub(crate) fn over(kv: Arc<dyn KvStore>, vec: Arc<dyn VectorStore>) -> Self {
        let store = OnceCell::new();
        let _ = store.set(Some((kv, vec)));
        Self { db: None, store }
    }

    fn store(&self) -> Option<&Opened> {
        self.store
            .get_or_init(|| {
                let s =
                    Arc::new(kludge_storage::SqliteStore::open_read_only(self.db.as_ref()?).ok()?);
                Some((s.clone() as Arc<dyn KvStore>, s as Arc<dyn VectorStore>))
            })
            .as_ref()
    }

    fn kv(&self) -> Option<Arc<dyn KvStore>> {
        self.store().map(|(kv, _)| kv.clone())
    }

    /// Every profile's name.
    fn profiles(&self) -> Vec<String> {
        self.kv()
            .and_then(|kv| kludge_storage::EnvStore::new(kv).list().ok())
            .unwrap_or_default()
    }

    /// The `[profiles] active` profile (`--profile` absent).
    #[cfg(feature = "tab-cloud")]
    fn default_profile(&self) -> String {
        let Some(kv) = self.kv() else {
            return String::new();
        };
        let store = kludge_storage::ConfigStore::new(kv);
        let snap =
            crate::config_hub::load_snapshot(&store, &crate::config_hub::Overrides::from_env());
        snap.config.profiles.starting_profile().to_string()
    }

    /// The `kg` symbols whose name or qualname starts with `prefix`
    /// (`Index::symbol`: exact, then a full-text prefix; at most 50).
    fn symbols(&self, prefix: &str) -> Vec<String> {
        let Some((kv, vec)) = self.store() else {
            return Vec::new();
        };
        let index = crate::kg_cmd::lookup_index(kv.clone(), vec.clone());
        let mut out = Vec::new();
        for s in index.symbol(None, prefix) {
            out.push(s.name);
            out.push(s.qualname);
        }
        out
    }

    /// The indexed roots (`kg --repo`).
    fn roots(&self) -> Vec<String> {
        let Some((kv, vec)) = self.store() else {
            return Vec::new();
        };
        crate::kg_cmd::lookup_index(kv.clone(), vec.clone())
            .indexed_roots()
            .into_iter()
            .map(|r| r.display().to_string())
            .collect()
    }

    /// Every request's `collection/folder/name`, in tree order.
    #[cfg(feature = "tab-http")]
    fn requests(&self) -> Vec<String> {
        let Some(kv) = self.kv() else {
            return Vec::new();
        };
        // `list_headless` builds the tab, which wants a runtime handle; it
        // runs nothing on it.
        let Ok(rt) = tokio::runtime::Builder::new_current_thread().build() else {
            return Vec::new();
        };
        kludge_tab_http::list_headless(kv, rt.handle().clone(), "")
            .map(|rows| rows.into_iter().map(|r| r.path).collect())
            .unwrap_or_default()
    }

    /// Every `collection` and `collection/folder` the requests are in.
    #[cfg(feature = "tab-http")]
    fn folders(&self) -> Vec<String> {
        folders_of(&self.requests())
    }

    /// The saved provider entries' names (never the Valkey listing).
    #[cfg(feature = "tab-http")]
    fn providers(&self) -> Vec<String> {
        self.kv()
            .map(|kv| kludge_tab_http::saved_provider_names(kv.as_ref()))
            .unwrap_or_default()
    }

    /// Every note, newest first.
    #[cfg(feature = "tab-notes")]
    fn notes(&self) -> Vec<kludge_tab_notes::cli::NoteRecord> {
        self.store()
            .map(|(_, vec)| kludge_tab_notes::cli::all_notes(vec.as_ref()))
            .unwrap_or_default()
    }

    /// The Cloud tab's stored Valkey connections, then `profile`.
    #[cfg(feature = "tab-cloud")]
    fn conns(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .kv()
            .and_then(|kv| {
                kludge_tab_cloud::connections::ConnStore::new(kv)
                    .list()
                    .ok()
            })
            .unwrap_or_default()
            .into_iter()
            .map(|c| c.name)
            .collect();
        out.push("profile".into());
        out
    }

    /// The profile's scoped S3 buckets / DynamoDB tables (`S3_BUCKETS` /
    /// `DYNAMODB_TABLES`): what the store knows without a request.
    #[cfg(feature = "tab-cloud")]
    fn scoped(&self, profile: Option<&str>, tables: bool) -> Vec<String> {
        let Some(kv) = self.kv() else {
            return Vec::new();
        };
        let profile = profile.map_or_else(|| self.default_profile(), str::to_string);
        let Ok(Some(env)) = crate::valkey_reader::profile_env(&kv, &profile) else {
            return Vec::new();
        };
        if tables {
            kludge_tab_cloud::scoped::configured_tables(&env)
        } else {
            kludge_tab_cloud::scoped::configured_buckets(&env)
        }
        .unwrap_or_default()
    }
}

/// `paths`' parents: `api`, `api/users` for `api/users/list`, each once,
/// in order.
#[cfg(feature = "tab-http")]
fn folders_of(paths: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in paths {
        for (i, _) in p.match_indices('/') {
            let f = &p[..i];
            if !out.iter().any(|o| o == f) {
                out.push(f.to_string());
            }
        }
    }
    out
}

/// The candidates for `words` (the words after the program name, the last
/// one being completed), narrowed to that word's prefix (any case), each
/// once, in order.
pub(crate) fn candidates(n: &Names, kl: bool, words: &[String]) -> Vec<String> {
    let (cur, before): (&str, &[String]) = match words.split_last() {
        Some((c, b)) => (c.as_str(), b),
        None => ("", &[]),
    };
    let all: Vec<String> = match before.split_first() {
        None => top_words(kl),
        Some((flag, [])) if flag == "--tab" || flag == "-t" => tabs(),
        Some((area, rest)) => area_words(n, area, rest, cur),
    };
    narrow(all, cur)
}

/// The candidates starting with `cur` (any case), duplicates dropped.
fn narrow(all: Vec<String>, cur: &str) -> Vec<String> {
    let want = cur.to_lowercase();
    let mut out: Vec<String> = Vec::new();
    for c in all {
        if c.to_lowercase().starts_with(&want) && !out.contains(&c) {
            out.push(c);
        }
    }
    out
}

/// The first word: the subcommands this build has and, under `kl`, the
/// tabs.
fn top_words(kl: bool) -> Vec<String> {
    let mut out: Vec<String> = crate::edit_args::DISPATCH_WORDS
        .iter()
        .filter(|w| !matches!(**w, "env" | "__complete"))
        .filter(|w| !matches!(**w, "http" | "notes" | "cloud") || crate::app::tab_in_build(w))
        .map(|w| w.to_string())
        .collect();
    if kl {
        out.extend(tabs());
    }
    out
}

/// The tabs this build has, in the default order.
fn tabs() -> Vec<String> {
    kludge_config::DEFAULT_TABS
        .iter()
        .filter(|k| crate::app::tab_in_build(k))
        .map(|k| k.to_string())
        .collect()
}

/// The verb names of a `VERBS` table.
fn verb_names(verbs: &[(&str, &str)]) -> Vec<String> {
    verbs.iter().map(|(v, _)| v.to_string()).collect()
}

/// The words after `area`: its verb, else what follows the verb.
fn area_words(n: &Names, area: &str, rest: &[String], cur: &str) -> Vec<String> {
    match area {
        "kg" => match rest.split_first() {
            None => verb_names(crate::kg_cmd::VERBS),
            Some((verb, rest)) => after_verb(
                crate::kg_cmd::usage_of(verb),
                rest,
                cur,
                |flag| match flag {
                    "--repo" => n.roots(),
                    _ => Vec::new(),
                },
                |i, _| match (verb.as_str(), i) {
                    ("show" | "symbol" | "why", 0) => n.symbols(cur),
                    _ => Vec::new(),
                },
            ),
        },
        #[cfg(feature = "tab-http")]
        "http" => http_words(n, rest, cur),
        #[cfg(feature = "tab-notes")]
        "notes" => notes_words(n, rest, cur),
        #[cfg(feature = "tab-cloud")]
        "cloud" => cloud_words(n, rest, cur),
        "profile" => match rest {
            [] => ["list", "import", "export"].map(String::from).to_vec(),
            [v] if v == "import" || v == "export" => n.profiles(),
            _ => Vec::new(),
        },
        "completions" if rest.is_empty() => SHELLS.iter().map(|s| s.to_string()).collect(),
        _ => Vec::new(),
    }
}

/// The flags a usage line names (`--x`, `-n`), each with whether it takes
/// a value (`[--profile p]`, `[-n 20]`, `--repo <root>`: a word follows it
/// inside its bracket). Only the `kludge ...` lines are read, not the
/// description under them.
fn flags_of(usage: &str) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = Vec::new();
    for line in usage
        .lines()
        .filter(|l| l.trim_start().starts_with("kludge "))
    {
        let b = line.as_bytes();
        let mut i = 0;
        while i < b.len() {
            let at_word = i == 0 || matches!(b[i - 1], b' ' | b'[' | b'|' | b'(');
            if b[i] == b'-' && at_word {
                let mut j = i;
                while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'-') {
                    j += 1;
                }
                let flag = &line[i..j];
                let after = &b[j..];
                let value = after.first() == Some(&b' ')
                    && after.get(1).is_some_and(|c| !matches!(c, b'[' | b'-'));
                if flag.trim_start_matches('-').len() > 0 && !out.iter().any(|(f, _)| f == flag) {
                    out.push((flag.to_string(), value));
                }
                i = j.max(i + 1);
            } else {
                i += 1;
            }
        }
    }
    out
}

/// What follows a verb whose usage is `usage`: the value of a flag waiting
/// for one (`value_of(flag)`), the verb's flags when `cur` starts with
/// `-`, else its next positional (`positional(index, positionals so
/// far)`).
fn after_verb(
    usage: &str,
    rest: &[String],
    cur: &str,
    value_of: impl Fn(&str) -> Vec<String>,
    positional: impl Fn(usize, &[&str]) -> Vec<String>,
) -> Vec<String> {
    let flags = flags_of(usage);
    let takes = |w: &str| flags.iter().any(|(f, v)| f == w && *v);
    let mut pending: Option<&str> = None;
    let mut pos: Vec<&str> = Vec::new();
    for w in rest {
        if pending.take().is_some() {
            continue;
        }
        if w.starts_with('-') && w.len() > 1 {
            if takes(w) {
                pending = Some(w);
            }
        } else {
            pos.push(w);
        }
    }
    if let Some(f) = pending {
        return value_of(f);
    }
    if cur.starts_with('-') {
        return flags.into_iter().map(|(f, _)| f).collect();
    }
    positional(pos.len(), &pos)
}

/// The value given to `--profile` / `--env` in `rest`, if any.
#[cfg(feature = "tab-cloud")]
fn profile_in(rest: &[String]) -> Option<&str> {
    rest.windows(2)
        .rev()
        .find(|w| w[0] == "--profile" || w[0] == "--env")
        .map(|w| w[1].as_str())
}

#[cfg(feature = "tab-http")]
fn http_words(n: &Names, rest: &[String], cur: &str) -> Vec<String> {
    let Some((verb, rest)) = rest.split_first() else {
        let mut v = verb_names(crate::http_cmd::VERBS);
        v.extend(["import", "run"].map(String::from));
        return v;
    };
    after_verb(
        crate::http_cmd::usage_of(verb),
        rest,
        cur,
        |flag| match flag {
            "--profile" | "--env" => n.profiles(),
            "--lang" | "-l" => kludge_tab_http::CodeLang::NAMES
                .iter()
                .map(|s| s.to_string())
                .collect(),
            "--provider" => n.providers(),
            _ => Vec::new(),
        },
        |i, pos| match (verb.as_str(), i) {
            ("send" | "show" | "token" | "curl" | "code", 0) => n.requests(),
            ("hurl", 0) => {
                let mut v = n.requests();
                v.extend(n.folders());
                v
            }
            ("ls" | "run", 0) => n.folders(),
            ("history" | "providers", 0) => vec!["show".into()],
            ("providers", 1) if pos[0] == "show" => n.providers(),
            _ => Vec::new(),
        },
    )
}

#[cfg(feature = "tab-notes")]
fn notes_words(n: &Names, rest: &[String], cur: &str) -> Vec<String> {
    let Some((verb, rest)) = rest.split_first() else {
        let mut v = verb_names(crate::notes_cmd::VERBS);
        v.extend(["import", "add"].map(String::from));
        return v;
    };
    after_verb(
        crate::notes_cmd::usage_of(verb),
        rest,
        cur,
        |flag| match flag {
            "--category" => n.notes().into_iter().map(|r| r.category).collect(),
            _ => Vec::new(),
        },
        |i, _| match (verb.as_str(), i) {
            ("show" | "links", 0) => n.notes().into_iter().map(|r| r.title).collect(),
            _ => Vec::new(),
        },
    )
}

#[cfg(feature = "tab-cloud")]
fn cloud_words(n: &Names, rest: &[String], cur: &str) -> Vec<String> {
    let verbs = crate::cloud_cmd::quick::VERBS;
    let service_of = |v: &str| v.split_once(' ').map(|(s, _)| s.to_string());
    match rest {
        [] => {
            let mut v: Vec<String> = verbs.iter().filter_map(|(v, _)| service_of(v)).collect();
            v.extend(["check", "logout"].map(String::from));
            v
        }
        [svc] if svc == "check" || svc == "logout" => n.profiles(),
        [svc] => {
            let mut v: Vec<String> = verbs
                .iter()
                .filter_map(|(v, _)| v.strip_prefix(&format!("{svc} ")).map(String::from))
                .collect();
            if svc == "valkey" {
                v.extend(["list", "add", "rm"].map(String::from));
            }
            v
        }
        [svc, verb, rest @ ..] => {
            let profile = profile_in(rest);
            after_verb(
                crate::cloud_cmd::quick::usage_of(&format!("{svc} {verb}")),
                rest,
                cur,
                |flag| match flag {
                    "--profile" | "--env" => n.profiles(),
                    "--conn" => n.conns(),
                    _ => Vec::new(),
                },
                |i, _| match (svc.as_str(), verb.as_str(), i) {
                    ("s3", "ls" | "get", 0) => n.scoped(profile, false),
                    ("ddb", "scan" | "get", 0) => n.scoped(profile, true),
                    ("valkey", "rm", 0) => n.conns(),
                    _ => Vec::new(),
                },
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<String> {
        // A trailing space means "a fresh word": the last word is empty.
        let mut v: Vec<String> = s.split_whitespace().map(String::from).collect();
        if s.ends_with(' ') || s.is_empty() {
            v.push(String::new());
        }
        v
    }

    fn none() -> Names {
        Names {
            db: None,
            store: OnceCell::new(),
        }
    }

    #[test]
    fn the_first_word_and_the_verbs_come_from_the_tables() {
        let n = none();
        let top = candidates(&n, false, &w(""));
        for want in ["kg", "completions", "profile"] {
            assert!(top.iter().any(|t| t == want), "{want} in {top:?}");
        }
        assert!(
            !top.iter().any(|t| t == "env" || t == "__complete"),
            "{top:?}"
        );
        assert_eq!(cfg!(feature = "tab-http"), top.iter().any(|t| t == "http"));
        // `kl` adds the tabs; `kludge` does not.
        assert!(candidates(&n, true, &w("edi")).contains(&"editor".to_string()));
        assert!(candidates(&n, false, &w("edi")).is_empty());
        assert_eq!(candidates(&n, false, &w("kg sh")), ["show"]);
        assert_eq!(
            candidates(&n, false, &w("kg show x --")),
            ["--notes", "--repo", "--json"]
        );
        assert_eq!(candidates(&n, false, &w("completions ")), SHELLS);
        assert_eq!(candidates(&n, false, &w("--tab fi")), ["files"]);
        #[cfg(feature = "tab-http")]
        {
            let v = candidates(&n, false, &w("http "));
            for want in ["ls", "send", "hurl", "providers", "import", "run"] {
                assert!(v.iter().any(|t| t == want), "{want} in {v:?}");
            }
            assert_eq!(candidates(&n, false, &w("http code x --lang r")), ["rust"]);
        }
        #[cfg(feature = "tab-cloud")]
        {
            assert_eq!(
                candidates(&n, false, &w("cloud ")),
                ["s3", "ddb", "valkey", "vault", "check", "logout"]
            );
            assert_eq!(
                candidates(&n, false, &w("cloud ddb ")),
                ["ls", "scan", "get"]
            );
        }
        // No store: no live names, and no file was created.
        assert!(candidates(&n, false, &w("kg show lo")).is_empty());
    }

    #[test]
    fn usage_lines_say_which_flags_take_a_value() {
        let f = flags_of(
            "kludge http send <path> [-i] [--fail] [--provider <name>] [--profile p] [--json]\n\
             Send it; --provider fills the body.",
        );
        assert_eq!(
            f,
            [
                ("-i".to_string(), false),
                ("--fail".into(), false),
                ("--provider".into(), true),
                ("--profile".into(), true),
                ("--json".into(), false),
            ]
        );
        let f = flags_of("kludge kg index [<path>|--all] [--reset] [--json]");
        assert_eq!(f[0], ("--all".to_string(), false));
        let f = flags_of("kludge http hurl <p> [-o file] [--run [-- hurl args]]");
        assert_eq!(f, [("-o".to_string(), true), ("--run".into(), false)]);
    }

    /// The plan's test: `__complete http send api/` lists the fixture's
    /// request paths, read through a read-only open of its store.
    #[cfg(feature = "tab-http")]
    #[test]
    fn http_send_completes_the_request_paths() {
        let fx = crate::http_cmd::tests::Fixture::new();
        let ro = Arc::new(
            kludge_storage::SqliteStore::open_read_only(fx.dir.join("kludge.db")).unwrap(),
        );
        let n = Names::over(ro.clone(), ro);
        // The tree's order (`kl http ls`): subfolders first, then requests.
        assert_eq!(
            candidates(&n, false, &w("http send api/")),
            [
                "api/users/list",
                "api/users/get",
                "api/admin/purge",
                "api/ping"
            ]
        );
        assert_eq!(
            candidates(&n, true, &w("http send API/US")),
            ["api/users/list", "api/users/get"]
        );
        assert_eq!(
            candidates(&n, false, &w("http ls ")),
            ["api", "api/users", "api/admin", "providers"]
        );
        // A flag's value: the profiles, not the requests.
        let p = candidates(&n, false, &w("http send api/ping --profile d"));
        assert_eq!(p, ["dev"]);
        assert_eq!(
            candidates(&n, false, &w("http send --profile dev api/p")),
            ["api/ping"]
        );
    }

    /// The plan's test: `__complete notes show Mee` lists the matching
    /// titles.
    #[cfg(feature = "tab-notes")]
    #[test]
    fn notes_show_completes_the_titles() {
        let fx = crate::notes_cmd::tests::Fixture::new();
        let n = Names::over(fx.env.kv.clone(), fx.env.vec.clone());
        assert_eq!(
            candidates(&n, false, &w("notes show Mee")),
            ["Meeting notes", "Meeting agenda"]
        );
        assert_eq!(
            candidates(&n, false, &w("notes show mee")),
            ["Meeting notes", "Meeting agenda"]
        );
        assert!(candidates(&n, false, &w("notes ls --category wo")).contains(&"work".into()));
    }

    /// `kg show` completes symbol names from the index.
    #[test]
    fn kg_show_completes_the_symbols() {
        let (_r, db) = crate::kg_cmd::tests::indexed_fixture("complete-kg");
        let n = Names::over(db.clone(), db);
        let got = candidates(&n, false, &w("kg show load"));
        assert_eq!(got, ["load_user"]);
        let got = candidates(&n, false, &w("kg show UserRepo."));
        assert_eq!(got, ["UserRepo.find"]);
    }

    /// Each script passes its shell's syntax check (`zsh -n`, `bash -n`,
    /// `fish --no-execute`) when that shell is on PATH; skipped otherwise.
    #[test]
    fn the_scripts_parse() {
        for (shell, args) in [
            ("zsh", &["-n"][..]),
            ("bash", &["-n"][..]),
            ("fish", &["--no-execute"][..]),
        ] {
            let text = script(shell).unwrap();
            assert!(text.contains("kludge") && text.contains(" kl"), "{shell}");
            let dir = crate::search::test_dir(&format!("completions-{shell}"));
            let file = dir.join(format!("kludge.{shell}"));
            std::fs::write(&file, text).unwrap();
            match std::process::Command::new(shell)
                .args(args)
                .arg(&file)
                .output()
            {
                Err(_) => eprintln!("skipped: no {shell}"),
                Ok(o) => assert!(
                    o.status.success(),
                    "{shell} {args:?}: {}",
                    String::from_utf8_lossy(&o.stderr)
                ),
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
