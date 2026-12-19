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
//!   `cloud_cmd::quick`, `kg_cmd`, `db_cmd`) plus the area's older
//!   subcommands; `ask` and `keys` have no verbs, only the flags of
//!   `ask_cmd::USAGE` / `keys_cmd::USAGE` (`keys --tab`: the tabs,
//!   `global`, `cli`);
//! - a verb's flags (`-...`): read from that verb's usage line in the same
//!   table, which also says which flags take a value;
//! - live names, read from the store opened read-only
//!   (`SqliteStore::open_read_only`, nothing created or written, never the
//!   network): HTTP request paths (`kludge_tab_http::list_headless`) and
//!   `collection/folder` paths, saved provider entries (`http/providers`;
//!   the Valkey listing is a network read, so not here), note titles and
//!   categories (`kludge_tab_notes::cli::all_notes`), profile names, the
//!   Cloud tab's Valkey connections (plus `profile`), the buckets / tables
//!   the active profile names (`scoped::named_buckets` / `named_tables`:
//!   `S3_BUCKETS` or `AWS_S3_BUCKET_PREFIXES`, `DYNAMODB_TABLES` or
//!   `AWS_DYNAMODB_TABLES`), the HTTP token presets' prefixes (`http token
//!   --preset`), `kg` symbol names
//!   (`Index::symbol`'s exact-then-prefix lookup) and indexed roots
//!   (`--repo`), the store's table names (`db rows` / `get` / `delete` /
//!   `drop` / `compact`), `--lang` / `--tab` / shell names. An area this
//!   build lacks answers nothing.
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

// zsh's `$words` hold each word as typed (`a\ \(b`, `'a (b'`): `(Q)` takes
// that quoting off before `__complete` sees them. `(Q)` leaves a word with
// an unclosed quote (`'a (b`) as it is, so when the result still holds
// `compstate[quote]` that quote is closed first (`compstate[quote]` is set
// after a closed one too). `compadd` (no `-Q`) quotes what it inserts, in
// the style the word was started in.
const ZSH: &str = r#"#compdef kludge kl
# kludge / kl completion for zsh: source <(kludge completions zsh)
_kludge() {
  local -a reply
  local q=${compstate[quote]}
  local cur=${(Q)words[CURRENT]} t=${words[CURRENT]}$q
  [[ -n $q && $cur == *$q* ]] && cur=${(Q)t}
  reply=("${(@f)$(command ${(Q)words[1]} __complete "${(@Q)words[2,CURRENT-1]}" "$cur" 2>/dev/null)}")
  reply=(${reply:#})
  if (( ${#reply} )); then
    compadd -U -- "${reply[@]}"
  else
    _files
  fi
}
compdef _kludge kludge kl
"#;

// bash's `COMP_WORDS` keep the quoting as typed and break on
// `COMP_WORDBREAKS` (the `:` of `repo:path#sym`, `(`, quotes), so the
// script splits `COMP_LINE` up to the cursor itself - on whitespace
// outside quotes, `\x` / `'...'` / `"..."` taken off, no `eval` - and
// hands `__complete` those words. A reply replaces readline's word (`$2`:
// it starts after the last unquoted `COMP_WORDBREAKS` character, or after
// an open quote), so each candidate drops the part of its word typed
// before that and is quoted for where it lands: `printf %q`, or as an open
// quote needs it (readline closes the quote). No candidate: `-o default`,
// file names (bash 3.2 has no `compopt`).
const BASH: &str = r##"# kludge / kl completion for bash: source <(kludge completions bash)
__kludge_split() {
  local s=$1 n=${#1} i=0 c w= q= in=0
  __kludge_words=()
  __kludge_start=$n
  while (( i < n )); do
    c=${s:i:1}
    if [[ $q == "'" ]]; then
      if [[ $c == "'" ]]; then q=; else w+=$c; fi
    elif [[ $q == '"' ]]; then
      case $c in
        '"') q= ;;
        '\')
          case ${s:i+1:1} in
            '$'|'`'|'"'|'\') i=$((i + 1)); w+=${s:i:1} ;;
            *) w+=$c ;;
          esac ;;
        *) w+=$c ;;
      esac
    else
      case $c in
        ' '|$'\t'|$'\n')
          if (( in )); then __kludge_words+=("$w"); w=; in=0; fi
          i=$((i + 1))
          continue ;;
      esac
      if (( ! in )); then in=1; __kludge_start=$i; fi
      case $c in
        "'"|'"') q=$c ;;
        '\') i=$((i + 1)); w+=${s:i:1} ;;
        *) w+=$c ;;
      esac
    fi
    i=$((i + 1))
  done
  (( in )) || __kludge_start=$n
  __kludge_words+=("$w")
  __kludge_quote=$q
}
_kludge() {
  local line=${COMP_LINE:0:COMP_POINT} cur=$2 out w r pre q start keep
  local -a words
  __kludge_split "$line"
  words=("${__kludge_words[@]}")
  start=$__kludge_start
  keep=$(( ${#line} - ${#cur} - start ))
  (( keep > 0 )) || keep=0
  __kludge_split "${line:start:keep}"
  pre=${__kludge_words[${#__kludge_words[@]}-1]}
  q=$__kludge_quote
  out=$(command "${words[0]}" __complete "${words[@]:1}" 2>/dev/null)
  COMPREPLY=()
  [[ -n $out ]] || return 0
  while IFS= read -r w; do
    r=${w:${#pre}}
    case $q in
      "'") r=${r//\'/\'\\\'\'} ;;
      '"') r=${r//\\/\\\\}; r=${r//\"/\\\"}; r=${r//\$/\\\$}; r=${r//\`/\\\`} ;;
      *) [[ -z $r ]] || printf -v r '%q' "$r" ;;
    esac
    COMPREPLY+=("$r")
  done <<< "$out"
}
complete -o default -F _kludge kludge kl
"##;

// fish: `commandline -opc` gives the words before the cursor unescaped,
// `-ct` the current one as typed, so it is unescaped here; an unclosed
// quote fails `string unescape`, which leaves no prefix (fish narrows the
// list itself). fish quotes what it inserts.
const FISH: &str = r#"# kludge / kl completion for fish: kludge completions fish | source
function __kludge_complete
    set -l words (commandline -opc)
    set -l cur (commandline -ct | string unescape 2>/dev/null)
    command $words[1] __complete $words[2..-1] "$cur" 2>/dev/null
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

    /// Every table's name (`kludge db rows <table>`).
    fn tables(&self) -> Vec<String> {
        self.kv()
            .and_then(|kv| kv.tables().ok())
            .unwrap_or_default()
    }

    /// The remembered debug sets' names (`debug --set`).
    fn debug_sets(&self) -> Vec<String> {
        self.kv()
            .map(|kv| kludge_tab_editor::debug_set::set_names(&*kv))
            .unwrap_or_default()
    }

    /// Set `name`'s remembered apps as `--app` takes them
    /// (`api=/srv/api:5678:debugpy`).
    fn debug_set_apps(&self, name: &str) -> Vec<String> {
        let Some(row) = self
            .kv()
            .and_then(|kv| kludge_tab_editor::debug_set::load_set(&*kv, name))
        else {
            return Vec::new();
        };
        row.apps
            .iter()
            .map(|a| format!("{}={}:{}:{}", a.app, a.root, a.port, a.adapter.name()))
            .collect()
    }

    /// Every profile's name.
    fn profiles(&self) -> Vec<String> {
        self.kv()
            .and_then(|kv| kludge_storage::EnvStore::new(kv).list().ok())
            .unwrap_or_default()
    }

    /// The keys of profile `name`, http part first (names only, never a
    /// value).
    fn profile_keys(&self, name: &str) -> Vec<String> {
        let Some(p) = self
            .kv()
            .and_then(|kv| kludge_storage::EnvStore::new(kv).load(name).ok().flatten())
        else {
            return Vec::new();
        };
        p.http.iter().chain(&p.env).map(|v| v.key.clone()).collect()
    }

    /// The configured `[[agents]]` names (`slm eval --agent`), from the
    /// stored `config` document (the built-in default without one).
    fn agent_names(&self) -> Vec<String> {
        let Some(kv) = self.kv() else {
            return Vec::new();
        };
        let store = kludge_storage::ConfigStore::new(kv);
        let snap =
            crate::config_hub::load_snapshot(&store, &crate::config_hub::Overrides::from_env());
        snap.config.agents.iter().map(|a| a.name.clone()).collect()
    }

    /// The `[profiles] active` profile (`--profile` absent).
    #[cfg(any(feature = "tab-cloud", feature = "tab-http"))]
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
    /// (`Index::symbol`: exact, then a full-text prefix; at most 50). A
    /// `path#sym` / `repo:path#sym` prefix keeps its head as typed: the
    /// candidates are `<head>#<qualname>` of the symbols it resolves to
    /// (`kg show`'s own resolution).
    fn symbols(&self, prefix: &str) -> Vec<String> {
        let Some((kv, vec)) = self.store() else {
            return Vec::new();
        };
        let index = crate::kg_cmd::lookup_index(kv.clone(), vec.clone());
        let mut out = Vec::new();
        if let Some((head, sym)) = prefix.split_once('#') {
            if sym.trim().is_empty() {
                return out;
            }
            for s in crate::kg_cmd::resolve_symbols(&index, prefix, None) {
                out.push(format!("{head}#{}", s.qualname));
                out.push(format!("{head}#{}", s.name));
            }
            return out;
        }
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

    /// Every request, in tree order (`kl http ls`'s rows).
    #[cfg(feature = "tab-http")]
    fn request_rows(&self) -> Vec<kludge_tab_http::RequestRow> {
        let Some(kv) = self.kv() else {
            return Vec::new();
        };
        // `list_headless` builds the tab, which wants a runtime handle; it
        // runs nothing on it.
        let Ok(rt) = tokio::runtime::Builder::new_current_thread().build() else {
            return Vec::new();
        };
        kludge_tab_http::list_headless(kv, rt.handle().clone(), "").unwrap_or_default()
    }

    /// Every request's `collection/folder/name`, in tree order.
    #[cfg(feature = "tab-http")]
    fn requests(&self) -> Vec<String> {
        self.request_rows().into_iter().map(|r| r.path).collect()
    }

    /// Every `collection` and `collection/folder` the requests are in.
    #[cfg(feature = "tab-http")]
    fn folders(&self) -> Vec<String> {
        folders_of(&self.request_rows())
    }

    /// The collections' names (`import --curl --collection`).
    #[cfg(feature = "tab-http")]
    fn collections(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for r in self.request_rows() {
            if !out.contains(&r.collection) {
                out.push(r.collection);
            }
        }
        out
    }

    /// The folders of `collection` (any case), without its name
    /// (`import --curl --folder`).
    #[cfg(feature = "tab-http")]
    fn folders_in(&self, collection: &str) -> Vec<String> {
        let rows: Vec<_> = self
            .request_rows()
            .into_iter()
            .filter(|r| r.collection.eq_ignore_ascii_case(collection))
            .collect();
        let prefix = rows.first().map(|r| r.collection.len() + 1).unwrap_or(0);
        folders_of(&rows)
            .into_iter()
            .filter_map(|f| f.get(prefix..).map(str::to_string))
            .filter(|f| !f.is_empty())
            .collect()
    }

    /// The HTTP entries' names (8.1): of `collection` (any case) when one
    /// is named, else every collection's, each once.
    #[cfg(feature = "tab-http")]
    fn entries(&self, collection: Option<&str>) -> Vec<String> {
        let Some(kv) = self.kv() else {
            return Vec::new();
        };
        let mut out: Vec<String> = Vec::new();
        for e in kludge_tab_http::entries::load_all(&*kv) {
            if collection.is_some_and(|c| !c.eq_ignore_ascii_case(&e.collection)) {
                continue;
            }
            if !out.contains(&e.name) {
                out.push(e.name);
            }
        }
        out
    }

    /// The collection a request path on the line starts with (the
    /// longest stored name that prefixes it).
    #[cfg(feature = "tab-http")]
    fn collection_of(&self, path: &str) -> Option<String> {
        self.collections()
            .into_iter()
            .filter(|c| {
                let (p, c) = (path.to_lowercase(), c.to_lowercase());
                p == c || p.starts_with(&format!("{c}/"))
            })
            .max_by_key(|c| c.len())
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

    /// The S3 buckets / DynamoDB tables the profile names (the Cloud
    /// tab's resolver, `scoped::named_buckets` / `named_tables`:
    /// `S3_BUCKETS`, else `AWS_S3_BUCKET_PREFIXES` expanded;
    /// `DYNAMODB_TABLES`, else `AWS_DYNAMODB_TABLES`): what the store
    /// knows without a request.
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
            kludge_tab_cloud::scoped::named_tables(&env).map(|n| n.names)
        } else {
            kludge_tab_cloud::scoped::named_buckets(&env)
                .and_then(Result::ok)
                .map(|n| n.names)
        }
        .unwrap_or_default()
    }

    /// The token presets' prefixes `profile` (else `[profiles] active`)
    /// defines, in the tab's order (`kludge_tab_http::presets_headless`:
    /// the store only, never the network).
    #[cfg(feature = "tab-http")]
    fn presets(&self, profile: Option<&str>) -> Vec<String> {
        let Some(kv) = self.kv() else {
            return Vec::new();
        };
        let Ok(rt) = tokio::runtime::Builder::new_current_thread().build() else {
            return Vec::new();
        };
        let req = kludge_tab_http::HeadlessReq {
            profile: profile.map_or_else(|| self.default_profile(), str::to_string),
            ..kludge_tab_http::HeadlessReq::default()
        };
        kludge_tab_http::presets_headless(kv, rt.handle().clone(), &req)
            .map(|v| v.into_iter().map(|p| p.prefix).collect())
            .unwrap_or_default()
    }
}

/// `paths`' parents: `api`, `api/users` for `api/users/list`, each once,
/// in order.
#[cfg(feature = "tab-http")]
fn folders_of(rows: &[kludge_tab_http::RequestRow]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |f: String| {
        if !out.contains(&f) {
            out.push(f);
        }
    };
    // From the row's parts, never by splitting `path`: a request name
    // may hold a `/` (`POST /v1/items`).
    for r in rows {
        add(r.collection.clone());
        let mut acc = r.collection.clone();
        for level in r.folder.iter().flat_map(|f| f.split('/')) {
            acc = format!("{acc}/{level}");
            add(acc.clone());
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
        Some((flag, rest)) if flag == "--tab" || flag == "-t" => tab_words(n, rest, cur),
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

/// After `kludge --tab`: the tab, then `--request` (the request paths, as
/// `http show` completes them) and `--profile` (the profiles).
fn tab_words(n: &Names, rest: &[String], cur: &str) -> Vec<String> {
    let usage = crate::tab_open::TAB_USAGE.replacen(" --tab <tab>", "", 1);
    after_verb(
        &usage,
        rest,
        cur,
        |flag| match flag {
            #[cfg(feature = "tab-http")]
            "--request" => n.requests(),
            "--profile" => n.profiles(),
            _ => Vec::new(),
        },
        |i, _| if i == 0 { tabs() } else { Vec::new() },
    )
}

/// After `kludge debug`: `vscode` (then a directory: the file fallback) or
/// the set flags; `--set` the remembered sets, `--app` the remembered apps
/// of the set on the line, `--entry` / `--ended` their names (8.15),
/// `--reason` `-`. 8.19: `--project` / `--profile` (then their own flags;
/// the names are Issei's, never looked up here).
fn debug_words(n: &Names, rest: &[String]) -> Vec<String> {
    let project_flags = || {
        ["--env", "--apps", "--debug-apps", "--env-policy", "--stop"]
            .map(String::from)
            .to_vec()
    };
    let is_project = rest.iter().any(|w| {
        ["--project", "--profile"]
            .iter()
            .any(|f| w == f || w.starts_with(&format!("{f}=")))
    });
    if is_project {
        return match rest.last().map(String::as_str) {
            Some(
                "--project" | "--profile" | "--env" | "--apps" | "--debug-apps" | "--env-policy",
            ) => Vec::new(),
            _ => project_flags(),
        };
    }
    let flags = || {
        [
            "--set",
            "--app",
            "--entry",
            "--native",
            "--ended",
            "--reason",
            "--relaunch",
            "--close",
            "--join",
        ]
        .map(String::from)
        .to_vec()
    };
    let set_apps = || {
        let set = rest.iter().enumerate().find_map(|(i, w)| match w.split_once('=') {
            Some(("--set", v)) => Some(v.to_string()),
            _ if w == "--set" => rest.get(i + 1).cloned(),
            _ => None,
        });
        set.map(|s| n.debug_set_apps(&s)).unwrap_or_default()
    };
    let names = || {
        set_apps()
            .into_iter()
            .filter_map(|a| a.split_once('=').map(|(name, _)| name.to_string()))
            .collect::<Vec<_>>()
    };
    match rest.first().map(String::as_str) {
        None => {
            let mut v = vec!["vscode".to_string(), "--project".into(), "--profile".into()];
            v.extend(flags());
            v.push("--native-check".into());
            v
        }
        Some("vscode") => Vec::new(),
        Some("--native-check") if rest.len() == 1 => vec!["--json".to_string()],
        Some("--native-check") => Vec::new(),
        Some(_) => match rest.last().map(String::as_str) {
            Some("--set") => n.debug_sets(),
            Some("--app") => set_apps(),
            Some("--entry") => names().into_iter().map(|a| format!("{a}=")).collect(),
            Some("--native") | Some("--ended") => names(),
            Some("--reason") => vec!["-".to_string()],
            _ => flags(),
        },
    }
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
                    ("show" | "symbol", 0) => {
                        let mut v = vec![crate::stdin_query::STDIN.to_string()];
                        v.extend(n.symbols(cur));
                        v
                    }
                    ("why", 0) => n.symbols(cur),
                    ("search", 0) => vec![crate::stdin_query::STDIN.to_string()],
                    _ => Vec::new(),
                },
            ),
        },
        // No verbs: its flags, from its usage line; `--tab` the tabs this
        // build has, `global`, `cli`.
        "keys" => after_verb(
            crate::keys_cmd::USAGE,
            rest,
            cur,
            |flag| match flag {
                "--tab" => {
                    let mut v = tabs();
                    v.extend(["global", "cli"].map(String::from));
                    v
                }
                _ => Vec::new(),
            },
            |i, _| match i {
                0 => vec![crate::stdin_query::STDIN.to_string()],
                _ => Vec::new(),
            },
        ),
        // No verbs: its flags, from its usage line.
        "ask" => after_verb(
            crate::ask_cmd::USAGE,
            rest,
            cur,
            |flag| match flag {
                "--agent" => n.agent_names(),
                "--profile" | "--env" => n.profiles(),
                "--repo" => n.roots(),
                _ => Vec::new(),
            },
            |i, _| match i {
                0 => vec![crate::stdin_query::STDIN.to_string()],
                _ => Vec::new(),
            },
        ),
        #[cfg(feature = "tab-http")]
        "http" => http_words(n, rest, cur),
        #[cfg(feature = "tab-notes")]
        "notes" => notes_words(n, rest, cur),
        #[cfg(feature = "tab-cloud")]
        "cloud" => cloud_words(n, rest, cur),
        "profile" => match rest.split_first() {
            None => verb_names(crate::profile_cmd::VERBS),
            Some((verb, rest)) => after_verb(
                crate::profile_cmd::usage_of(verb),
                rest,
                cur,
                |_| Vec::new(),
                |i, pos| match (verb.as_str(), i) {
                    ("list", _) => Vec::new(),
                    (_, 0) => n.profiles(),
                    ("set", 1) | ("unset", _) => n.profile_keys(pos[0]),
                    _ => Vec::new(),
                },
            ),
        },
        "slm" => match rest.split_first() {
            None => verb_names(crate::slm_cmd::VERBS),
            Some((verb, rest)) => after_verb(
                crate::slm_cmd::usage_of(verb),
                rest,
                cur,
                |flag| match flag {
                    "--agent" => n.agent_names(),
                    "--set" if verb == "recall" => ["dev", "eval"].map(String::from).to_vec(),
                    "--set" => ["commits", "chat", "tests"].map(String::from).to_vec(),
                    "--compute" => ["both", "auto", "metal", "cpu"].map(String::from).to_vec(),
                    _ => Vec::new(),
                },
                |_, _| Vec::new(),
            ),
        },
        "db" => match rest.split_first() {
            None => verb_names(crate::db_cmd::VERBS),
            Some((verb, rest)) => after_verb(
                crate::db_cmd::usage_of(verb),
                rest,
                cur,
                |_| Vec::new(),
                |i, _| match (verb.as_str(), i) {
                    ("rows" | "get" | "delete" | "drop" | "compact", 0) => n.tables(),
                    ("clear-history", 0) => {
                        ["config", "profiles", "http"].map(String::from).to_vec()
                    }
                    _ => Vec::new(),
                },
            ),
        },
        "embeddings" => match rest.split_first() {
            None => verb_names(crate::embeddings_cmd::VERBS),
            Some((verb, rest)) => after_verb(
                crate::embeddings_cmd::usage_of(verb),
                rest,
                cur,
                |_| Vec::new(),
                |_, _| Vec::new(),
            ),
        },
        "debug" => debug_words(n, rest),
        "completions" if rest.is_empty() => SHELLS.iter().map(|s| s.to_string()).collect(),
        // `--model`: the published local models; its flags; a file after
        // `--from` is the script's file fallback.
        "fetch-models" if rest.last().is_some_and(|w| w == "--model") => {
            kludge_config::PUBLISHED_LOCAL
                .iter()
                .map(|p| p.name.to_string())
                .collect()
        }
        "fetch-models" if cur.starts_with('-') => crate::fetch_models::FLAGS
            .iter()
            .filter(|f| !rest.iter().any(|w| w == *f))
            .map(|f| f.to_string())
            .collect(),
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
        let mut v: Vec<String> = flags.into_iter().map(|(f, _)| f).collect();
        // 7.1: `-` (the query on stdin) where the verb takes one.
        if cur == crate::stdin_query::STDIN
            && positional(pos.len(), &pos)
                .iter()
                .any(|c| c == crate::stdin_query::STDIN)
        {
            v.insert(0, crate::stdin_query::STDIN.into());
        }
        return v;
    }
    positional(pos.len(), &pos)
}

/// The value given to `--profile` / `--env` in `rest`, if any.
#[cfg(any(feature = "tab-cloud", feature = "tab-http"))]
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
        v.extend(["import", "run", "open"].map(String::from));
        return v;
    };
    let profile = profile_in(rest);
    // The collection `--entry` names an entry of: `--collection`'s, else
    // the request path's (the first word that is not a flag).
    let entry_collection = rest
        .windows(2)
        .rev()
        .find(|w| w[0] == "--collection")
        .map(|w| w[1].clone())
        .or_else(|| {
            rest.iter()
                .find(|a| !a.starts_with('-'))
                .and_then(|p| n.collection_of(p))
        });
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
            "--entry" => n.entries(entry_collection.as_deref()),
            "--format" => kludge_tab_http::export::CollectionFormat::ALL
                .iter()
                .map(|f| f.name().to_string())
                .collect(),
            "--provider" => n.providers(),
            "--preset" => n.presets(profile),
            "--collection" => n.collections(),
            "--folder" => n.folders_in(
                rest.windows(2)
                    .rev()
                    .find(|w| w[0] == "--collection")
                    .map_or(kludge_tab_http::import::CURL_COLLECTION, |w| w[1].as_str()),
            ),
            _ => Vec::new(),
        },
        |i, pos| match (verb.as_str(), i) {
            ("send" | "show" | "token" | "curl" | "code" | "open", 0) => n.requests(),
            ("hurl", 0) => {
                let mut v = n.requests();
                v.extend(n.folders());
                v
            }
            ("ls" | "run", 0) => n.folders(),
            ("history", 0) => vec!["show".into(), crate::stdin_query::STDIN.into()],
            ("providers", 0) => vec!["show".into(), "save".into()],
            ("providers", 1) if pos[0] == "show" || pos[0] == "save" => n.providers(),
            ("providers", 2) if pos[0] == "save" => vec![crate::stdin_query::STDIN.into()],
            ("export", 0) => n.collections(),
            ("entries", 0) => {
                let mut v = vec!["delete".to_string()];
                v.extend(n.collections());
                v.extend(n.requests());
                v
            }
            ("entries", 1) if pos[0] == "delete" => n.collections(),
            ("entries", 2) if pos[0] == "delete" => n.entries(Some(pos[1])),
            // 8.9: `flows [filter] | show | targets | delete <c> <n> | adopt`.
            ("flows", 0) => ["show", "targets", "delete", "adopt"]
                .map(String::from)
                .to_vec(),
            ("flows", 1) if matches!(pos[0], "show" | "targets" | "delete") => n.collections(),
            ("flows", 2) if matches!(pos[0], "show" | "targets" | "delete") => {
                n.entries(Some(pos[1]))
            }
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
            ("search", 0) => vec![crate::stdin_query::STDIN.to_string()],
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
            v.extend(["check", "login", "logout"].map(String::from));
            v
        }
        [login, rest @ ..] if login == "login" => after_verb(
            crate::cloud_cmd::quick::usage_of("login"),
            rest,
            cur,
            |flag| match flag {
                "--profile" | "--env" => n.profiles(),
                _ => Vec::new(),
            },
            |i, _| if i == 0 { n.profiles() } else { Vec::new() },
        ),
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

    /// `debug`: `vscode` and the set flags; `--set` the remembered sets,
    /// `--app` the apps of the set on the line, as `--app` takes them.
    #[test]
    fn debug_completes_sets_and_apps() {
        let store = Arc::new(kludge_storage::SqliteStore::open_in_memory().unwrap());
        let row = serde_json::json!({"v": 1, "name": "demo", "front": "api", "apps": [
            {"app": "api", "root": "/srv/api", "port": 5678, "adapter": "debugpy", "enabled": true}]});
        store
            .put(
                kludge_tab_editor::debug_set::DEBUG_SETS_TREE,
                b"demo",
                &serde_json::to_vec(&row).unwrap(),
            )
            .unwrap();
        let n = Names::over(store.clone(), store);
        let all = [
            "--set",
            "--app",
            "--entry",
            "--native",
            "--ended",
            "--reason",
            "--relaunch",
            "--close",
            "--join",
        ];
        let mut first = vec!["vscode", "--project", "--profile"];
        first.extend(all);
        first.push("--native-check");
        assert_eq!(candidates(&n, false, &w("debug ")), first);
        assert_eq!(
            candidates(&n, false, &w("debug --native-check ")),
            ["--json"]
        );
        assert!(candidates(&n, false, &w("debug --native-check --json ")).is_empty());
        assert_eq!(
            candidates(&n, false, &w("debug --project acme ")),
            ["--env", "--apps", "--debug-apps", "--env-policy", "--stop"]
        );
        assert!(candidates(&n, false, &w("debug --project acme --env ")).is_empty());
        assert_eq!(candidates(&n, false, &w("debug --set demo --ended ")), ["api"]);
        assert_eq!(candidates(&n, false, &w("debug --set demo --entry ")), ["api="]);
        assert_eq!(candidates(&n, false, &w("debug --set demo --ended api --reason ")), ["-"]);
        assert_eq!(candidates(&n, false, &w("debug --set ")), ["demo"]);
        assert_eq!(
            candidates(&n, false, &w("debug --set demo --app ")),
            ["api=/srv/api:5678:debugpy"]
        );
        assert_eq!(
            candidates(&n, false, &w("debug --set=demo --app ")),
            ["api=/srv/api:5678:debugpy"]
        );
        assert_eq!(candidates(&n, false, &w("debug --set demo -")), all);
        assert!(candidates(&n, false, &w("debug vscode ")).is_empty());
    }

    /// 7.1: a query that can come from stdin completes `-`.
    #[test]
    fn a_stdin_query_completes_the_dash() {
        let n = none();
        for line in ["kg search -", "kg symbol -", "kg show -", "ask -"] {
            let got = candidates(&n, false, &w(line));
            assert!(got.iter().any(|c| c == "-"), "{line}: {got:?}");
        }
        assert!(candidates(&n, false, &w("kg search -")).iter().any(|c| c == "--json"));
        assert!(!candidates(&n, false, &w("kg roots -")).iter().any(|c| c == "-"));
        #[cfg(feature = "tab-notes")]
        assert!(candidates(&n, false, &w("notes search -")).iter().any(|c| c == "-"));
        #[cfg(feature = "tab-http")]
        assert!(candidates(&n, false, &w("http history -")).iter().any(|c| c == "-"));
        assert!(crate::db_cmd::VERBS.iter().any(|(v, _)| *v == "seal"));
        let db = candidates(&n, false, &w("db "));
        for verb in ["seal", "recover", "unlock"] {
            assert!(db.iter().any(|c| c == verb), "{verb} in {db:?}");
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
        assert_eq!(candidates(&n, false, &w("db r")), ["rows", "recover"]);
        assert_eq!(candidates(&n, false, &w("embe")), ["embeddings"]);
        assert_eq!(candidates(&n, false, &w("as")), ["ask"]);
        // `keys`: its flags, `--tab` the tabs, `global`, `cli`.
        assert_eq!(candidates(&n, false, &w("ke")), ["keys"]);
        assert_eq!(
            candidates(&n, false, &w("keys split -")),
            ["--tab", "-n", "--json", "--tsv"]
        );
        assert_eq!(candidates(&n, false, &w("keys -"))[0], "-");
        let tabs = candidates(&n, false, &w("keys split --tab "));
        for want in ["editor", "git", "files", "global", "cli"] {
            assert!(tabs.iter().any(|t| t == want), "{want} in {tabs:?}");
        }
        assert_eq!(candidates(&n, false, &w("keys x --tab gl")), ["global"]);
        assert_eq!(
            candidates(&n, false, &w("ask how -")),
            [
                "--agent",
                "--profile",
                "--repo",
                "--k",
                "--budget",
                "--dry-run",
                "--json"
            ]
        );
        assert!(candidates(&n, false, &w("ask how --budget ")).is_empty());
        assert_eq!(candidates(&n, false, &w("embeddings ")), ["check"]);
        assert_eq!(candidates(&n, false, &w("embeddings check -")), ["--json"]);
        assert_eq!(
            candidates(&n, false, &w("db rows t -")),
            ["--prefix", "-n", "--after", "--json"]
        );
        assert_eq!(
            candidates(&n, false, &w("db get t k --")),
            ["--reveal", "--json"]
        );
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
                ["s3", "ddb", "valkey", "vault", "check", "login", "logout"]
            );
            assert_eq!(
                candidates(&n, false, &w("cloud login -")),
                ["--vault", "--profile", "--json"]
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
        // 8.4: `providers save <name> -`.
        assert_eq!(candidates(&n, false, &w("http providers s")), ["show", "save"]);
        assert_eq!(candidates(&n, false, &w("http providers save p ")), ["-"]);
        // A flag's value: the profiles, not the requests.
        let p = candidates(&n, false, &w("http send api/ping --profile d"));
        assert_eq!(p, ["dev"]);
        assert_eq!(
            candidates(&n, false, &w("http send --profile dev api/p")),
            ["api/ping"]
        );
        // `token --preset`: the profile's preset prefixes (read-only).
        assert_eq!(
            candidates(&n, false, &w("http token --profile dev --preset ")),
            ["JWT"]
        );
        assert!(candidates(&n, false, &w("http token -")).contains(&"--preset".to_string()));
        assert_eq!(candidates(&n, false, &w("http pre")), ["presets"]);
    }

    /// `kludge --tab http --request <path>` and `kl http open <path>`
    /// complete the request paths as `http show` does; `--profile` the
    /// profiles; `--tab` alone still the tabs.
    #[cfg(feature = "tab-http")]
    #[test]
    fn tab_request_and_http_open_complete_the_request_paths() {
        let fx = crate::http_cmd::tests::Fixture::new();
        let ro = Arc::new(
            kludge_storage::SqliteStore::open_read_only(fx.dir.join("kludge.db")).unwrap(),
        );
        let n = Names::over(ro.clone(), ro);
        let users = ["api/users/list", "api/users/get"];
        assert_eq!(candidates(&n, false, &w("--tab h")), ["http"]);
        assert_eq!(candidates(&n, false, &w("-t http --request api/us")), users);
        assert_eq!(
            candidates(&n, true, &w("--tab http --request API/US")),
            users
        );
        assert_eq!(
            candidates(&n, false, &w("--tab http --request api/ping --profile d")),
            ["dev"]
        );
        assert_eq!(
            candidates(&n, false, &w("--tab http -")),
            ["--request", "--profile"]
        );
        assert_eq!(candidates(&n, false, &w("http op")), ["open"]);
        assert_eq!(candidates(&n, true, &w("http open api/us")), users);
        assert_eq!(
            candidates(&n, false, &w("http open api/ping --profile d")),
            ["dev"]
        );
        assert_eq!(candidates(&n, false, &w("http open -")), ["--profile"]);
    }

    /// 8.1: `--entry` offers the entries (of the path's collection, or
    /// `--collection`'s), `--format` the two formats, `export` the
    /// collections, `entries delete <c>` that collection's entries.
    #[cfg(feature = "tab-http")]
    #[test]
    fn http_entry_and_format_complete_the_entries_and_the_formats() {
        let fx = crate::http_cmd::tests::Fixture::new();
        for (col, name) in [("api", "nightly"), ("api", "weekly"), ("providers", "p1")] {
            let mut e = kludge_tab_http::entries::Entry::new(col, name);
            e.vars.insert("ID".into(), "1".into());
            kludge_tab_http::entries::save(&*fx.kv, e, false).unwrap();
        }
        let ro = Arc::new(
            kludge_storage::SqliteStore::open_read_only(fx.dir.join("kludge.db")).unwrap(),
        );
        let n = Names::over(ro.clone(), ro);
        assert_eq!(
            candidates(&n, false, &w("http send api/ping --entry ")),
            ["nightly", "weekly"]
        );
        assert_eq!(
            candidates(&n, false, &w("http show api/users/list --entry n")),
            ["nightly"]
        );
        assert_eq!(
            candidates(
                &n,
                false,
                &w("http import --curl x --collection providers --entry ")
            ),
            ["p1"]
        );
        assert_eq!(
            candidates(&n, false, &w("http export api --format ")),
            ["postman", "curl", "hurl"]
        );
        assert_eq!(
            candidates(&n, false, &w("http export ")),
            ["api", "providers"]
        );
        assert_eq!(
            candidates(&n, false, &w("http entries delete api ")),
            ["nightly", "weekly"]
        );
        // 8.9: `http flows` - its words, then a collection and a flow.
        assert_eq!(
            candidates(&n, false, &w("http flows ")),
            ["show", "targets", "delete", "adopt"]
        );
        assert_eq!(
            candidates(&n, false, &w("http flows targets api ")),
            ["nightly", "weekly"]
        );
        let v = candidates(&n, false, &w("http "));
        assert!(v.iter().any(|x| x == "export") && v.iter().any(|x| x == "entries"));
        assert!(v.iter().any(|x| x == "flows"));
        let f = flags_of(crate::http_cmd::usage_of("export"));
        for (flag, takes) in [
            ("--format", true),
            ("--out", true),
            ("--force", false),
            ("--profile", true),
            ("--json", false),
        ] {
            assert!(f.contains(&(flag.to_string(), takes)), "{flag} in {f:?}");
        }
        assert!(flags_of(crate::http_cmd::usage_of("send")).contains(&("--entry".into(), true)));
        assert!(flags_of(crate::http_cmd::usage_of("import")).contains(&("--entry".into(), true)));
    }

    /// `http import` completes `--curl`'s flags (from its usage line),
    /// `--collection` the collections, `--folder` that collection's
    /// folders; a request name holding `/` makes no folder.
    #[cfg(feature = "tab-http")]
    #[test]
    fn http_import_completes_the_curl_flags_collections_and_folders() {
        let fx = crate::http_cmd::tests::Fixture::new();
        kludge_tab_http::import::import_curl(
            &fx.kv,
            "curl -X POST https://h.test/v1/items",
            &kludge_tab_http::import::CurlImportOpts::default(),
        )
        .unwrap();
        let f = flags_of(crate::http_cmd::usage_of("import"));
        for (flag, takes) in [
            ("--link", false),
            ("--curl", true),
            ("--collection", true),
            ("--folder", true),
            ("--name", true),
            ("--replace", false),
            ("--dry-run", false),
            ("--json", false),
            // 7.7: `import <url>`.
            ("--preset", true),
            ("--token", false),
            ("--profile", true),
        ] {
            assert!(f.contains(&(flag.to_string(), takes)), "{flag} in {f:?}");
        }
        let ro = Arc::new(
            kludge_storage::SqliteStore::open_read_only(fx.dir.join("kludge.db")).unwrap(),
        );
        let n = Names::over(ro.clone(), ro);
        let v = candidates(&n, false, &w("http import --curl x --"));
        for want in [
            "--collection",
            "--folder",
            "--name",
            "--replace",
            "--dry-run",
        ] {
            assert!(v.iter().any(|t| t == want), "{want} in {v:?}");
        }
        assert_eq!(
            candidates(&n, false, &w("http import --curl x --collection ")),
            ["api", "curl", "providers"]
        );
        assert_eq!(
            candidates(
                &n,
                false,
                &w("http import --curl x --collection api --folder ")
            ),
            ["users", "admin"]
        );
        assert!(
            candidates(&n, false, &w("http import --curl x --folder ")).is_empty(),
            "the curl collection has no folder: `POST /v1/items` is a name"
        );
        assert_eq!(
            candidates(&n, false, &w("http ls ")),
            ["api", "api/users", "api/admin", "curl", "providers"]
        );
    }

    /// `kl cloud s3 ls` / `ddb scan` complete the names the profile
    /// gives in any of the four keys (the resolver; no request).
    #[cfg(feature = "tab-cloud")]
    #[test]
    fn cloud_completes_the_named_buckets_and_tables() {
        let fx = crate::cloud_cmd::quick::tests::Fixture::new();
        let envs = kludge_storage::EnvStore::new(fx.kv.clone());
        let mut dev = envs.load("dev").unwrap().unwrap();
        for (k, v) in [
            ("AWS_S3_BUCKET_PREFIXES", "app, data"),
            ("AWS_SAML_ACCOUNT", "123"),
            ("AWS_DYNAMODB_TABLES", "legacy-1,legacy-2"),
        ] {
            dev.set(kludge_storage::Section::Env, k, v);
        }
        envs.save(&dev).unwrap();
        let ro = Arc::new(
            kludge_storage::SqliteStore::open_read_only(fx.dir.join("kludge.db")).unwrap(),
        );
        let n = Names::over(ro.clone(), ro);
        assert_eq!(
            candidates(&n, false, &w("cloud s3 ls ")),
            ["app-123-us-east-1", "data-123-us-east-1"]
        );
        assert_eq!(
            candidates(&n, false, &w("cloud ddb scan --profile dev l")),
            ["legacy-1", "legacy-2"]
        );
        assert!(candidates(&n, false, &w("cloud login ")).contains(&"dev".to_string()));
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

    /// `profile`: the verbs from its table, their flags, the profile names
    /// and, for `set` / `unset`, the profile's keys (names, never values).
    #[test]
    fn profile_completes_verbs_flags_names_and_keys() {
        let (_s, kv, dir) = crate::profile_cmd::tests::fixture("complete-profile");
        drop(kv);
        let db = Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap());
        let n = Names::over(db.clone(), db);
        assert_eq!(
            candidates(&n, false, &w("profile ")),
            ["list", "show", "set", "unset", "export", "import"]
        );
        assert_eq!(
            candidates(&n, false, &w("profile set dev K -")),
            ["--http", "--env", "--secret", "--plain", "--json"]
        );
        assert_eq!(
            candidates(&n, false, &w("profile show dev --")),
            ["--http", "--env", "--all", "--reveal", "--json"]
        );
        assert_eq!(candidates(&n, false, &w("profile show de")), ["dev"]);
        assert_eq!(candidates(&n, false, &w("profile export de")), ["dev"]);
        assert_eq!(
            candidates(&n, false, &w("profile unset dev BASE_URL API_")),
            ["API_KEY", "API_TOKEN"]
        );
        assert_eq!(candidates(&n, false, &w("profile set dev DB")), ["DB_URL"]);
        assert!(candidates(&n, false, &w("profile set dev DB_URL x")).is_empty());
        assert!(candidates(&n, false, &w("profile list ")).is_empty());
        assert!(candidates(&n, false, &w("profile import dev ")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `fetch-models`: its flags (`--from` among them), each once; a word
    /// that is not a flag falls back to file names. Opens no store.
    #[test]
    fn fetch_models_completes_its_flags() {
        let n = Names::open(std::env::temp_dir().join("kludge-complete-none/kludge.db"));
        assert!(candidates(&n, false, &w("fetch")).contains(&"fetch-models".to_string()));
        assert_eq!(
            candidates(&n, false, &w("fetch-models --")),
            ["--llm", "--from", "--force", "--model", "--help"]
        );
        assert_eq!(
            candidates(&n, false, &w("fetch-models --llm --f")),
            ["--from", "--force"]
        );
        assert!(candidates(&n, false, &w("fetch-models --llm --from ")).is_empty());
        // `--model`: the published local models.
        assert_eq!(
            candidates(&n, false, &w("fetch-models --llm --model ")),
            ["llama3.2-3b-v3", "llama3.2-3b-v4"]
        );
        assert_eq!(
            candidates(&n, false, &w("fetch-models --llm --model llama3.2-3b-v4")),
            ["llama3.2-3b-v4"]
        );
    }

    /// `slm`: the verbs, each verb's flags, `--set` / `--compute` choices
    /// and `--agent` names from the stored config's `[[agents]]`.
    #[test]
    fn slm_completes_verbs_and_agent_names() {
        let (_s, kv, dir) = crate::profile_cmd::tests::fixture("complete-slm");
        kludge_storage::ConfigStore::new(kv.clone())
            .save(
                "config",
                "[[agents]]\nname = \"local\"\nkind = \"local\"\n\n[[agents]]\nname = \"copilot\"\nkind = \"acp\"\n\n[[agents]]\nname = \"copilot-cheap\"\nkind = \"acp\"\n",
            )
            .unwrap();
        drop(kv);
        let db = Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap());
        let n = Names::over(db.clone(), db);
        assert!(candidates(&n, false, &w("sl")).contains(&"slm".to_string()));
        assert_eq!(
            candidates(&n, false, &w("slm ")),
            ["dataset", "eval", "bench", "recall"]
        );
        assert_eq!(candidates(&n, false, &w("slm recall --set ")), ["dev", "eval"]);
        assert_eq!(
            candidates(&n, false, &w("slm eval --agent ")),
            ["local", "copilot", "copilot-cheap"]
        );
        assert_eq!(
            candidates(&n, false, &w("slm eval --agent local --agent copilot")),
            ["copilot", "copilot-cheap"]
        );
        assert_eq!(candidates(&n, false, &w("slm eval --set ")), ["commits", "chat", "tests"]);
        assert_eq!(
            candidates(&n, false, &w("slm bench --compute m")),
            ["metal"]
        );
        let flags = candidates(&n, false, &w("slm eval --"));
        for f in ["--set", "--agent", "--repo", "--data", "--n", "--no-rate", "--seed", "--json"] {
            assert!(flags.contains(&f.to_string()), "{f}: {flags:?}");
        }
        let flags = candidates(&n, false, &w("slm dataset --"));
        for f in ["--repo", "--all", "--since", "--author", "--holdout", "--max-chars", "--seed"] {
            assert!(flags.contains(&f.to_string()), "{f}: {flags:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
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
        // `repo:path#sym` and `path#sym`: the head kept as typed.
        let repo = crate::kg_cmd::repo_label(_r.to_str().unwrap()).to_string();
        let got = candidates(&n, false, &w(&format!("kg show {repo}:users.py#lo")));
        assert_eq!(got, [format!("{repo}:users.py#load_user")]);
        let got = candidates(&n, false, &w("kg show users.py#UserRepo.f"));
        assert_eq!(got, ["users.py#UserRepo.find"]);
        assert!(candidates(&n, false, &w("kg show nosuchrepo:users.py#lo")).is_empty());
        assert!(candidates(&n, false, &w("kg show users.py#")).is_empty());
    }

    /// The fake program's candidates: a space, parentheses, `:` and `#`.
    const FAKE_NAMES: &[&str] = &[
        "cfaas-aws (REAL AWS - costs money - the AWS step only)/bedrock-addition/start addition (StartFlowExecution)",
        "repo:src/lib.rs#load_user",
        "Meeting notes",
    ];

    /// Drive `shell` (with the args `shell_args`) over its completion
    /// script and `driver`, with a fake `kl` first on a sandboxed `PATH`:
    /// it logs its argv (`A:<arg>` lines, then `END`) and prints the
    /// [`FAKE_NAMES`] starting with its last argument. `(stdout, the fake's
    /// calls)`, or `None` when the shell is not on PATH.
    fn drive(shell: &str, shell_args: &[&str], driver: &str) -> Option<(String, Vec<Vec<String>>)> {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::search::test_dir(&format!("completions-drive-{shell}"));
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let kl = bin.join("kl");
        std::fs::write(
            &kl,
            "#!/bin/sh\n\
             for a in \"$@\"; do printf 'A:%s\\n' \"$a\" >> \"$KL_LOG\"; done\n\
             printf 'END\\n' >> \"$KL_LOG\"\n\
             last=\n\
             for last in \"$@\"; do :; done\n\
             while IFS= read -r n; do\n\
               case $n in \"$last\"*) printf '%s\\n' \"$n\" ;; esac\n\
             done < \"$KL_NAMES\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&kl, std::fs::Permissions::from_mode(0o755)).unwrap();
        let names = dir.join("names");
        std::fs::write(&names, FAKE_NAMES.join("\n") + "\n").unwrap();
        let file = dir.join(format!("kludge.{shell}"));
        std::fs::write(&file, script(shell).unwrap()).unwrap();
        let log = dir.join("log");
        let out = match std::process::Command::new(shell)
            .args(shell_args)
            .arg(driver)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("SCRIPT", &file)
            .env("KL_LOG", &log)
            .env("KL_NAMES", &names)
            .output()
        {
            Err(_) => {
                eprintln!("skipped: no {shell}");
                let _ = std::fs::remove_dir_all(&dir);
                return None;
            }
            Ok(o) => o,
        };
        assert!(
            out.status.success(),
            "{shell}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let mut calls = Vec::new();
        let mut cur = Vec::new();
        for l in std::fs::read_to_string(&log).unwrap_or_default().lines() {
            match l.strip_prefix("A:") {
                Some(a) => cur.push(a.to_string()),
                None => calls.push(std::mem::take(&mut cur)),
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        Some((String::from_utf8_lossy(&out.stdout).into_owned(), calls))
    }

    /// `drive`'s stdout split at its `--case` lines (the text before the
    /// first dropped).
    fn cases(stdout: &str) -> Vec<Vec<String>> {
        stdout
            .split("--case\n")
            .skip(1)
            .map(|c| c.lines().map(String::from).collect())
            .collect()
    }

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|s| s.to_string()).collect()
    }

    /// zsh: a word typed escaped (`cfaas-aws\ \(REAL`) or quoted reaches
    /// `__complete` unquoted, and `compadd` (stubbed: it prints its
    /// arguments) gets the full name, without `-Q`, so zsh quotes it.
    #[test]
    fn zsh_hands_complete_the_unquoted_words() {
        let driver = r#"
compdef() { : }
compadd() { print -r -- "--compadd"; print -rl -- "$@" }
_files() { print -r -- "--files" }
source "$SCRIPT"
c() { CURRENT=$#words; print -r -- "--case"; _kludge }
words=(kl http send 'cfaas-aws\ \(REAL'); c
words=(kl http send "'cfaas-aws (REAL'"); c
words=(kl http send '"cfaas-aws (REAL"'); c
words=(kl kg show 'repo:src/lib.rs#lo'); c
words=(kl notes show 'Meeting\ no'); c
words=(kl http send zzz); c
typeset -A compstate
compstate[quote]="'"
words=(kl http send "'cfaas-aws (REA"); c
compstate[quote]='"'
words=(kl http send '"cfaas-aws (REA'); c
compstate[quote]="'"
words=(kl http send "'cfaas-aws (REA'"); c
"#;
        let Some((stdout, calls)) = drive("zsh", &["-f", "-c"], driver) else {
            return;
        };
        let full = FAKE_NAMES[0];
        let got = cases(&stdout);
        let added = |names: &[&str]| {
            let mut v = argv(&["--compadd", "-U", "--"]);
            v.extend(argv(names));
            v
        };
        assert_eq!(calls.len(), 9, "{calls:?}");
        // Inside an open quote (`compstate[quote]`): the quote closed, then
        // taken off; zsh sets `compstate[quote]` after a closed one too.
        for i in 6..9 {
            assert_eq!(
                calls[i],
                argv(&["__complete", "http", "send", "cfaas-aws (REA"]),
                "case {i}"
            );
            assert_eq!(got[i], added(&[full]), "case {i}");
        }
        for i in 0..3 {
            assert_eq!(
                calls[i],
                argv(&["__complete", "http", "send", "cfaas-aws (REAL"]),
                "case {i}"
            );
            assert_eq!(got[i], added(&[full]), "case {i}");
        }
        assert_eq!(
            calls[3],
            argv(&["__complete", "kg", "show", "repo:src/lib.rs#lo"])
        );
        assert_eq!(got[3], added(&["repo:src/lib.rs#load_user"]));
        assert_eq!(
            calls[4],
            argv(&["__complete", "notes", "show", "Meeting no"])
        );
        assert_eq!(got[4], added(&["Meeting notes"]));
        assert_eq!(got[5], argv(&["--files"]));
    }

    /// bash: the script splits `COMP_LINE` itself, so an escaped or quoted
    /// word reaches `__complete` unquoted and `repo:path#sym` is one word
    /// (`COMP_WORDS` breaks it at the `:`). Each reply replaces readline's
    /// word (`$2`) and, put back on the line and read by bash again, is
    /// the full name: `printf %q` outside quotes, raw inside an open quote
    /// (readline adds the closing one).
    #[test]
    fn bash_hands_complete_the_unquoted_words_and_quotes_the_reply() {
        let driver = r#"
source "$SCRIPT"
# t <line> <readline's word: $2> <the closing quote readline adds>
t() {
  local line=$1 cur=$2 close=$3 r a
  COMP_LINE=$line
  COMP_POINT=${#line}
  COMPREPLY=()
  _kludge kl "$cur" ""
  echo "--case"
  for r in "${COMPREPLY[@]}"; do
    printf 'reply:%s\n' "$r"
    eval "set -- ${line:0:${#line}-${#cur}}$r$close"
    for a; do :; done
    printf 'reread:%s\n' "$a"
  done
}
full='cfaas-aws (REAL AWS - costs money - the AWS step only)/bedrock-addition/start addition (StartFlowExecution)'
printf 'want:%s\n' "$(printf %q "$full")"
COMP_WORDS=(kl http send 'cfaas-aws\ \(REAL'); COMP_CWORD=3
t 'kl http send cfaas-aws\ \(REAL' 'cfaas-aws\ \(REAL' ''
COMP_WORDS=(kl http send "'cfaas-aws (REAL'"); COMP_CWORD=3
t "kl http send 'cfaas-aws (REAL'" "'cfaas-aws (REAL'" ''
COMP_WORDS=(kl http send '"cfaas-aws (REAL"'); COMP_CWORD=3
t 'kl http send "cfaas-aws (REAL"' '"cfaas-aws (REAL"' ''
COMP_WORDS=(kl http send "'cfaas-aws (REA"); COMP_CWORD=3
t "kl http send 'cfaas-aws (REA" 'cfaas-aws (REA' "'"
COMP_WORDS=(kl http send '"cfaas-aws (REA'); COMP_CWORD=3
t 'kl http send "cfaas-aws (REA' 'cfaas-aws (REA' '"'
COMP_WORDS=(kl kg show repo : 'src/lib.rs#lo'); COMP_CWORD=5
t 'kl kg show repo:src/lib.rs#lo' 'src/lib.rs#lo' ''
COMP_WORDS=(kl notes show 'Meeting\ no'); COMP_CWORD=3
t 'kl notes show Meeting\ no' 'Meeting\ no' ''
COMP_WORDS=(kl http send ''); COMP_CWORD=3
t 'kl http send zzz' 'zzz' ''
"#;
        let Some((stdout, calls)) = drive("bash", &["--norc", "--noprofile", "-c"], driver) else {
            return;
        };
        let full = FAKE_NAMES[0];
        let want = stdout
            .lines()
            .find_map(|l| l.strip_prefix("want:"))
            .unwrap()
            .to_string();
        assert!(want.contains("\\ \\("), "{want}");
        let got = cases(&stdout);
        let reply = |r: &str, reread: &str| vec![format!("reply:{r}"), format!("reread:{reread}")];
        assert_eq!(calls.len(), 8, "{calls:?}");
        // Escaped, closed '...', closed "...": the `%q` full name.
        for i in 0..3 {
            assert_eq!(
                calls[i],
                argv(&["__complete", "http", "send", "cfaas-aws (REAL"]),
                "case {i}"
            );
            assert_eq!(got[i], reply(&want, full), "case {i}");
        }
        // Inside an open quote: as typed, readline closes the quote.
        for i in 3..5 {
            assert_eq!(
                calls[i],
                argv(&["__complete", "http", "send", "cfaas-aws (REA"]),
                "case {i}"
            );
            assert_eq!(got[i], reply(full, full), "case {i}");
        }
        // `repo:path#sym`: one word for `__complete`; the reply is the part
        // after the `:` (readline's word).
        assert_eq!(
            calls[5],
            argv(&["__complete", "kg", "show", "repo:src/lib.rs#lo"])
        );
        assert_eq!(got[5].len(), 2, "{:?}", got[5]);
        assert!(got[5][0].starts_with("reply:src/lib.rs"), "{:?}", got[5]);
        assert_eq!(got[5][1], "reread:repo:src/lib.rs#load_user");
        assert_eq!(
            calls[6],
            argv(&["__complete", "notes", "show", "Meeting no"])
        );
        assert_eq!(got[6], reply("Meeting\\ notes", "Meeting notes"));
        // No candidate: no reply (`-o default` lists the files).
        assert_eq!(calls[7], argv(&["__complete", "http", "send", "zzz"]));
        assert!(got[7].is_empty(), "{:?}", got[7]);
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
