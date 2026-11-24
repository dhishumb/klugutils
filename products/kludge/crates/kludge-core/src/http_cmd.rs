//! `kludge http import <path> [--link]` - a collection into the HTTP
//! tab's store from the command line: a Bruno folder (`bruno.json`), a
//! Postman v2.1 export or an OpenAPI 3 file (YAML or JSON), detected by
//! content. `--link` keeps a Bruno folder linked (`R` in the sidebar
//! re-reads it; `[http] watch_linked` watches it). `--curl '<command>'`
//! (or `--curl -` for stdin, or a file holding one) adds one request to
//! the `curl` collection: the command goes through a temp file so the
//! server path is the same one.
//!
//! With a server running the import goes through it
//! (`ClientMsg::HttpImport`), so every session's HTTP tab re-reads its
//! collections; otherwise it writes the store directly, after the
//! server's first-start work (profile seeding and migration), exactly as
//! `kludge profile import` does. Insomnia v4 exports and HAR 1.2 files
//! import the same way.
//!
//! `kludge http run <collection[/folder]> [--data f] [--env p] [--report
//! out.xml|out.json] [--iterations n] [--delay ms] [--bail]` runs a
//! collection or folder headless - the HTTP tab's runner
//! (`kludge_tab_http::run_headless`): scripts, checks, iterations, the
//! data file's rows as `{{vars}}`, bail - prints a line per step, writes
//! the report (JUnit XML, or JSON for `.json`) and exits 1 when a step
//! failed. It reads the store directly (no cookie, profile or history
//! write; a token preset's token goes to the shared `http/oauth_tokens`
//! cache, as on any send - SQLite's busy timeout orders that write with a
//! running server's), so it works with or without a server.
//!
//! The quick-access verbs (`docs/plans/cli-quick-access.md`; `kl http ls`
//! is the subcommand, `kl http` alone the tab) - `ls`, `show`, `send`,
//! `token <path> | --preset <PREFIX>`, `presets`, `curl`, `code`,
//! `history [show]`, `providers [show]` - follow
//! the `cli_out` contract (data on stdout, messages on stderr, `--json`,
//! exit 0 / 1 / 2, `--profile` / `--env`, default the `[profiles] active`
//! one). Each is [`run_verb`] over a [`CliEnv`]: the store opened
//! directly (no server needed), the config's `[http.providers]` and
//! `[http] history_body_kb`, and - only for the providers verbs and `send
//! --provider` - a Valkey reader over the CLI's own Cloud hub (none
//! without the Cloud addon: `(needs the Cloud addon)`). They drive the
//! HTTP tab headless (`kludge_tab_http::{list,show,send,token,export}
//! _headless`), so a send is the tab's send. Writes: the OAuth token cache
//! (as `http run`) and a send's history entry - nothing else.
//!
//! `hurl <path|collection[/folder]> [-o file] [--run [-- hurl args]]`
//! writes the requests as a hurl file (`kludge_tab_http::export_headless`
//! with `ExportFormat::Hurl`: `{{KEY}}` kept, auth over variables, what
//! hurl cannot say a comment plus a stderr warning); `--run`
//! (`hurl_run_headless`) runs `hurl --test` on it with the values in a
//! 0600 variables file, the profile's `[env]` part applied.

use std::path::PathBuf;
use std::sync::Arc;

use color_eyre::eyre::eyre;
use kludge_storage::{EnvStore, KvStore};
use kludge_tab_api::ValkeyReader;
use kludge_tab_http::import::{
    CurlDone, CurlError, CurlImportOpts, CurlImported, import_curl_matched, is_curl_command,
};
use kludge_tab_http::{CodeLang, ExportFormat, HeadlessReq, RequestEdit, SendError};
use serde_json::json;

use crate::cli_out::{Args, Out, Usage, table};

/// Run `kludge http <args>`.
pub fn run(rt: tokio::runtime::Handle, args: &[String]) -> color_eyre::Result<()> {
    match args.first().map(String::as_str) {
        None | Some("--help") | Some("-h") | Some("help") => {
            print_help();
            Ok(())
        }
        // `kl http open <path>`: `kludge --tab http --request <path>`.
        Some("open") => match crate::tab_open::parse_http_open(&args[1..]) {
            Ok(open) => crate::open_tab_session(open),
            Err(u) => crate::cli_out::exit(
                Out::usage_error(crate::tab_open::OPEN_USAGE, format_args!("http open: {u}"))
                    .emit(),
            ),
        },
        Some(verb) if is_verb(verb) => {
            // A usage error answers before the store opens.
            let mut cmd = match parse_verb(verb, &args[1..]) {
                Ok(c) => c,
                Err(u) => return crate::cli_out::exit(usage(verb, u).emit()),
            };
            if let Verb::History { query, .. } = &mut cmd.verb
                && let Err(out) =
                    crate::stdin_query::resolve(query, &mut crate::stdin_query::RealStdin)
            {
                return crate::cli_out::exit(out.emit());
            }
            // `send --edit -`: the edit is read (and checked) before the
            // store opens.
            if let Err(out) = resolve_edit(&mut cmd, &mut crate::stdin_query::RealStdin) {
                return crate::cli_out::exit(out.emit());
            }
            // `providers save <name> -`: the body is read before the store
            // opens.
            if let Err(out) = resolve_provider_body(&mut cmd, &mut crate::stdin_query::RealStdin) {
                return crate::cli_out::exit(out.emit());
            }
            let env = CliEnv::open(rt, cmd.needs_valkey())?;
            crate::cli_out::exit(exec(&env, cmd).emit())
        }
        Some("import") => {
            let rest = &args[1..];
            if rest.iter().any(|a| a == "--help" || a == "-h") {
                println!("{IMPORT_USAGE}");
                return Ok(());
            }
            if rest
                .iter()
                .any(|a| a == "--curl" || a.starts_with("--curl="))
            {
                return crate::cli_out::exit(import_curl_cli(rest));
            }
            // 7.7: a link (`http://` / `https://`) is the URL import.
            if rest.iter().any(|a| is_url(a)) {
                return crate::cli_out::exit(import_url_cli(rt, rest));
            }
            let (path, link) = parse_import(rest)?;
            import(&path, link)
        }
        Some("run") => {
            let (mut opts, report) = parse_run(&args[1..])?;
            let cli = crate::config_cmd::open_store()?;
            // The providers collection's shared variable, when its copy is
            // empty (`[http.providers] security_context`).
            let snap = crate::config_hub::load_snapshot(
                &cli.store,
                &crate::config_hub::Overrides::from_env(),
            );
            opts.providers = Some(snap.config.http.providers.clone());
            let code = execute_run(cli.kv.clone(), rt, &opts, report.as_deref())?;
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        Some(other) => {
            print_help();
            Err(eyre!("http: unknown subcommand `{other}` - see above"))
        }
    }
}

/// The quick-access verbs and their usage lines (`kludge http <verb>`'s
/// help on a usage error; `print_help` lists them all).
pub(crate) const VERBS: &[(&str, &str)] = &[
    (
        "ls",
        "kludge http ls [collection[/folder]] [--json]\n\
         The requests in tree order: METHOD  collection/folder/name  url.",
    ),
    (
        "show",
        "kludge http show <path> [--entry <name>] [--reveal] [--profile p] [--var K=V]... [--json]\n\
         The request as it would go on the wire, {{KEY}} resolved; secret\n\
         values masked unless --reveal. --entry applies one of the collection's\n\
         entries (its vars over the profile's, its body and headers).",
    ),
    (
        "send",
        "kludge http send <path> [-i] [--fail] [--provider <name> | --entry <name>] [--edit -] [--profile p] [--var K=V]... [--json]\n\
         Send it: the status line to stderr, the body to stdout (pretty JSON on\n\
         a terminal, as received when piped); -i adds the headers; checks print\n\
         to stderr. Exit 1 when a check failed, or a non-2xx with --fail.\n\
         --provider fills the runprovider request's body from that provider first.\n\
         --entry applies one of the collection's entries first: its vars over the\n\
         profile's (under --var), its body, its headers (before --edit); one that is\n\
         not the collection's or does not apply to the request is exit 1.\n\
         --edit - reads one JSON object on stdin and sends the request changed by it\n\
         ({\"method\", \"url\", \"headers\": {\"Name\": \"value\" | null}, \"body\": \"...\" | null,\n\
         \"body_kind\", \"auth\": {\"preset\": \"<PREFIX>\"} | {\"bearer\": \"<token>\"} | null};\n\
         omitted fields keep the saved value, ******** keeps a masked one; auth\n\
         replaces the effective auth and any Authorization header for this send);\n\
         nothing is saved. A bad edit is exit 2 with one line, nothing sent.",
    ),
    (
        "token",
        "kludge http token <path> [--profile p] [--var K=V]... [--json]\n\
         kludge http token --preset <PREFIX> [--profile p] [--var K=V]... [--json]\n\
         The bearer token the request's auth produces (its token preset, OAuth\n\
         2.0 or Bearer), or token preset PREFIX's (no request needed), alone on\n\
         stdout; --json adds the expiry and the source (cache / fetched /\n\
         request). The same cache as the tab: a good token is reused.",
    ),
    (
        "presets",
        "kludge http presets [--profile p] [--var K=V]... [--json]\n\
         The token presets the profile defines, in the tab's order: PREFIX,\n\
         grant, the token endpoint's host, and the cached token's expiry\n\
         (cached, 12m left / -). Reads the token cache only: nothing is fetched.",
    ),
    (
        "curl",
        "kludge http curl <path> [--profile p] [--var K=V]... [--json]\n\
         The request as a curl command (the tab's yc).",
    ),
    (
        "code",
        "kludge http code <path> --lang py|js|go|rust|httpie [--profile p] [--var K=V]... [--json]\n\
         The request as code (the tab's yC).",
    ),
    (
        "hurl",
        "kludge http hurl <path|collection[/folder]> [-o file] [--run [-- hurl args]] [--profile p] [--var K=V]... [--json]\n\
         The request (or every request in a folder or collection) as a hurl file,\n\
         {{KEY}} kept and auth over variables ({{kludge_token}}); scripts, Digest /\n\
         NTLM / SigV4 auth and checks hurl cannot say become comments, one warning\n\
         each on stderr. --run runs `hurl --test` on it with the profile's values and\n\
         a fresh token in a 0600 variables file (removed afterwards; never argv).",
    ),
    (
        "history",
        "kludge http history [-n 20] [query|-] [--reveal] [--json]\n\
         kludge http history show <id> [--reveal] [--json]\n\
         Recent sends, newest first; a query matches the line or (full text) the\n\
         response body. `show` prints one entry: request, status, headers, body.\n\
         Secrets masked unless --reveal: credential and secret-named headers,\n\
         secret query values, secret JSON fields (and key=value text) in the bodies.",
    ),
    (
        "providers",
        "kludge http providers [filter] [--profile p] [--json]\n\
         kludge http providers show <name> [--profile p] [--json]\n\
         kludge http providers save <name> - [--profile p] [--json]\n\
         The provider names from Valkey ([http.providers]), a saved entry marked\n\
         `saved`; `show` prints the body the tab would fill for one. `save` reads\n\
         a body on stdin (one trailing newline dropped; {{KEY}} kept as typed) and\n\
         saves it as the provider's entry, as the tab's s does - the entry's header\n\
         kept; the name must be a listed provider or have an entry (else exit 1),\n\
         an empty body is exit 2. Through the server when one runs; the body is\n\
         never printed. --json: {name, saved, replaced, bytes}.",
    ),
    (
        "export",
        "kludge http export <collection> [--format postman|curl|hurl] [--out <path>|-] [--force] [--profile p] [--json]\n\
         The collection as a file to share, no secret value in it: a Postman v2.1\n\
         collection (default; its entries as examples marked _kludge, which\n\
         `kludge http import` reads back), a POSIX sh script of curl commands, or\n\
         a hurl file (each entry a block with its vars as [Options] variable:\n\
         lines; the head names every --variable / --secret it reads).\n\
         {{KEY}} stays a variable (${KEY} in curl); a token preset P is Bearer\n\
         {{P_TOKEN}}; a literal credential, a secret header / query / JSON field\n\
         becomes a {{NAME}} variable; secret vars go out with no value. --out\n\
         writes a file (0644; an existing one is exit 1 unless --force), default -\n\
         (stdout); --json (needs --out) prints {collection, format, path,\n\
         requests, folders, entries, vars, secrets_omitted}.",
    ),
    (
        "flows",
        "kludge http flows [filter] [--json]\n\
         kludge http flows show <collection> <name> [--reveal] [--json]\n\
         kludge http flows targets <collection> <name> [--json]\n\
         kludge http flows delete <collection> <name> [--json]\n\
         kludge http flows adopt [--dry-run] [--json]\n\
         Flows (8.9): named sets of vars, body and headers kept beside a collection,\n\
         filling its flow requests (executeFlow/{{FLOWID}}, previewWorkflow/{{FLOWID}}:\n\
         any request whose URL uses one of the flow's vars). The list: name  collection\n\
         FLOWID  targets, every collection; a filter matches the name, collection or\n\
         id; --json [{name, collection, flowid, targets, saved_at}]. `show`: one flow\n\
         whole (secrets masked unless --reveal; --json adds flowid and targets).\n\
         `targets`: the requests it fills, --json [{path, name, method, url}].\n\
         `delete`: removes it (through the running server when there is one; --json\n\
         {collection, flow, deleted}). `adopt`: requests saved with a flow id typed\n\
         in (executeFlow/<id>) in a collection that has the {{FLOWID}} request become\n\
         flows named after the id - a store backup first, each flow read back before\n\
         its request is deleted; a name another flow holds is skipped and reported.\n\
         --dry-run lists them and changes nothing. --json {dry_run, backup, moved:\n\
         [{request, collection, flow, flowid, target}], skipped: [{..., why}]}.\n\
         Through the running server when there is one.",
    ),
    (
        "entries",
        "kludge http entries <collection|path> [--reveal] [--json]\n\
         kludge http entries delete <collection> <name> [--json]\n\
         A collection's entries (flows; `kludge http flows` since 8.9, this verb\n\
         kept for older callers), or the ones that apply to request <path>: name\n\
         VAR=value ... (N headers, body); --json the entries whole. Secret values\n\
         masked unless --reveal. `delete` removes one (through the running server\n\
         when there is one); --json prints {collection, entry, deleted}.",
    ),
];

fn is_verb(word: &str) -> bool {
    VERBS.iter().any(|(v, _)| *v == word)
}

/// `kludge http import`'s usage (`import --help`, its usage errors and
/// the shell completion's flags).
pub(crate) const IMPORT_USAGE: &str = "\
kludge http import <path> [--link]
kludge http import <url> [--preset <PREFIX> | --token -] [--profile <p>] [--json]
kludge http import --curl <cmd|-> [--collection <name>] [--folder <a/b>] [--name <request name> | --entry <name>] [--profile <p>] [--replace] [--dry-run] [--json]
Import a collection: a Bruno folder (with bruno.json), a Postman v2.1
export, an OpenAPI 3 file, an Insomnia v4 export or a HAR 1.2 file; --link
keeps a Bruno folder linked. A kludge Postman export's entries (examples
marked _kludge) come back as entries.
<url> (http:// or https://): an OpenAPI 3 definition, the link itself, the
one a Swagger UI / ReDoc page at it names, else the origin's /openapi.json,
/v3/api-docs or /swagger.json - fetched here with --profile's connection
settings. The collection is named after info.title, BASE = its server URL
({{BASE}}/path; a profile's BASE wins), a folder per first tag. The same
definition URL again updates that collection: changed operations updated,
new ones added, gone ones removed; requests made in kludge, the vars, auth
and headers kept. A 401 / 403 is exit 3: retry with --preset <PREFIX> (that
token preset's token) or --token - (one line of stdin), sent as Bearer to
that origin only, never saved. --json prints {collection, source,
definition, created, requests, added, updated, removed, kept, paths}.
--curl (- reads the command from stdin) is matched first against the
requests of --collection (default `curl`): same method, the URL resolved
over the collection's and --profile's vars, path segments from the right
(a URL starting with {{VAR}} - {{BASE}}/x - absorbs the curl's origin and
leading segments whether or not the profile resolves it, so a curl from any
host matches; an origin typed out must equal the curl's; {{VAR}} captures,
also inside a segment like previewFlow{{FLOW_ID}}), {{VAR}} query params
captured. A
match is an ENTRY of the collection, no request added: vars = the captures,
the body when it differs, the headers minus Authorization / Cookie / Host /
Content-Length and minus the request's own; named --entry, else the first
captured value (none: exit 2); a taken name is exit 1 unless --replace; of
two equal matches the one whose resolved origin is the curl's wins, else
exit 1 (--name imports a request). Stdout: `added entry
<name> to <collection> (matches <path>; VAR=value; N headers, body)`.
No match (or --name): the request the command makes, into --folder a/b
(made when missing), named --name (default `METHOD /path`); a --name
already used in that folder is refused (exit 1) unless --replace; a default
name is made unique; stdout the path. --entry with no match is exit 1.
No match but a close one (a segment agrees, every differing one a near
spelling, or only the host / segment count / a query param differs): stderr
`http import: not an entry - nearest <path>: <why>`, --json `near: {path,
why}` (else null).
--dry-run decides the same, saves nothing (an entry's name: --entry, else
the first captured value, else null; a taken name not checked); a request
prints the parsed request, secret values masked. --json prints {kind,
collection, matched, entry, vars, headers, dropped, created, updated} (a
request adds folder, name, path, created_collection; path exactly as
`kludge http ls` prints it). With a server running it is saved through it
before this exits.";

/// Verb `verb`'s usage lines.
pub(crate) fn usage_of(verb: &str) -> &'static str {
    if verb == "import" {
        return IMPORT_USAGE;
    }
    if verb == "open" {
        return crate::tab_open::OPEN_USAGE;
    }
    VERBS
        .iter()
        .find(|(v, _)| *v == verb)
        .map_or("", |(_, u)| u)
}

/// A usage error of `verb` (exit 2, its help on stderr).
fn usage(verb: &str, u: Usage) -> Out {
    if let Some(problem) = u.0.strip_prefix(EDIT_PREFIX) {
        return edit_error(problem);
    }
    Out::usage_error(usage_of(verb), format_args!("http {verb}: {u}"))
}

/// A parsed quick-access verb.
#[derive(Debug, Clone, PartialEq)]
enum Verb {
    Ls {
        target: String,
    },
    Show {
        path: String,
        reveal: bool,
    },
    Send {
        path: String,
        include: bool,
        fail: bool,
        provider: Option<String>,
        /// `--edit -`.
        edit: Edit,
    },
    Token {
        path: String,
    },
    /// `token --preset <PREFIX>`.
    TokenPreset {
        prefix: String,
    },
    Presets,
    Curl {
        path: String,
    },
    Code {
        path: String,
        lang: CodeLang,
    },
    Hurl {
        target: String,
        out: Option<String>,
        run: bool,
        /// After `--`: hurl's own arguments (with `--run`).
        hurl_args: Vec<String>,
    },
    History {
        n: usize,
        query: String,
        reveal: bool,
    },
    HistoryShow {
        id: i64,
        reveal: bool,
    },
    Providers {
        filter: String,
    },
    ProviderShow {
        name: String,
    },
    /// `providers save <name> -` (8.4): `None` until stdin is read.
    ProviderSave {
        name: String,
        body: Option<ProviderBodyIn>,
    },
    /// `export <collection> [--format] [--out] [--force]` (8.1).
    Export {
        collection: String,
        format: kludge_tab_http::export::CollectionFormat,
        /// `None` / `-` = stdout.
        out: Option<String>,
        force: bool,
    },
    /// `entries <collection|path> [--reveal]` (8.1).
    Entries {
        target: String,
        reveal: bool,
    },
    /// `entries delete <collection> <name>` (8.1).
    EntriesDelete {
        collection: String,
        name: String,
    },
    /// `flows [filter]` (8.9).
    Flows {
        filter: String,
    },
    /// `flows show <collection> <name> [--reveal]`.
    FlowShow {
        collection: String,
        name: String,
        reveal: bool,
    },
    /// `flows targets <collection> <name>`.
    FlowTargets {
        collection: String,
        name: String,
    },
    /// `flows delete <collection> <name>`.
    FlowDelete {
        collection: String,
        name: String,
    },
    /// `flows adopt [--dry-run]`.
    FlowsAdopt {
        dry_run: bool,
    },
}

/// `send --edit`: none, `-` (stdin, not read yet), or the edit read.
#[derive(Debug, Clone, PartialEq, Default)]
enum Edit {
    #[default]
    No,
    Stdin,
    Read(RequestEdit),
}

/// The start of every `send --edit` problem line (exit 2).
pub(crate) const EDIT_PREFIX: &str = "kludge: http send --edit: ";

/// `--edit` was given something other than `-`.
pub(crate) const EDIT_TAKES_DASH: &str =
    "takes only - (one JSON object on stdin; never the edit in argv)";

/// Stdin is a terminal: the edit is never prompted for.
pub(crate) const EDIT_STDIN_IS_TERMINAL: &str = "stdin is a terminal - pipe the edit (printf %s '{\"url\":\"...\"}' | kludge http send <path> --edit -)";

/// The edit was never read (a caller skipped [`resolve_edit`]).
const EDIT_STDIN_UNREAD: &str = "the edit on stdin was not read";

/// The stderr line of an edit problem (`problem` is
/// `kludge_tab_http::request_edit::problem`'s, or one above).
pub(crate) fn edit_line(problem: &str) -> String {
    format!("{EDIT_PREFIX}{problem}")
}

/// An edit problem: exit 2, the one line, nothing else.
fn edit_error(problem: &str) -> Out {
    Out {
        notes: vec![edit_line(problem)],
        usage: true,
        ..Out::default()
    }
}

/// The stderr line naming what an edited send changed (field and header
/// names, never a value).
pub(crate) fn edited_note(edit: &RequestEdit) -> String {
    format!(
        "http send: edited for this send, not saved: {}",
        edit.summary()
    )
}

/// Read `send --edit -`'s JSON from `input` into `cmd` (no-op for any
/// other verb): a terminal stdin is refused, never waited on; a bad edit
/// is its one line (exit 2).
fn resolve_edit(cmd: &mut Cmd, input: &mut dyn crate::stdin_query::QueryInput) -> Result<(), Out> {
    let Verb::Send { edit, .. } = &mut cmd.verb else {
        return Ok(());
    };
    if *edit != Edit::Stdin {
        return Ok(());
    }
    if input.is_tty() {
        return Err(edit_error(EDIT_STDIN_IS_TERMINAL));
    }
    let text = input
        .read_all()
        .map_err(|e| edit_error(&format!("stdin: {e}")))?;
    *edit = Edit::Read(RequestEdit::parse(&text).map_err(|p| edit_error(&p))?);
    Ok(())
}

/// The start of every `providers save` failure line.
pub(crate) const SAVE_PREFIX: &str = "kludge: http providers save: ";

/// `providers save <name>` without `-`, or with something else.
const SAVE_TAKES_DASH: &str =
    "providers save <name> - reads the body on stdin (never the body in argv)";

/// Stdin is a terminal: the body is never prompted for.
pub(crate) const SAVE_STDIN_IS_TERMINAL: &str =
    "stdin is a terminal - pipe the body (printf %s '{...}' | kludge http providers save <name> -)";

/// A provider body read from stdin. Its `Debug` shows the length only: a
/// body can hold a credential.
#[derive(Clone, PartialEq)]
struct ProviderBodyIn(String);

impl std::fmt::Debug for ProviderBodyIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<{} bytes, not shown>", self.0.len())
    }
}

/// A `providers save` problem with stdin: exit 2, its one line.
fn save_usage_line(problem: &str) -> Out {
    Out {
        notes: vec![format!("{SAVE_PREFIX}{problem}")],
        usage: true,
        ..Out::default()
    }
}

/// Read `providers save <name> -`'s body from `input` into `cmd` (no-op
/// for any other verb): a terminal stdin is refused, never waited on;
/// one trailing newline is dropped; an empty body is exit 2.
fn resolve_provider_body(
    cmd: &mut Cmd,
    input: &mut dyn crate::stdin_query::QueryInput,
) -> Result<(), Out> {
    let Verb::ProviderSave { name, body } = &mut cmd.verb else {
        return Ok(());
    };
    if body.is_some() {
        return Ok(());
    }
    if input.is_tty() {
        return Err(save_usage_line(SAVE_STDIN_IS_TERMINAL));
    }
    let mut text = input
        .read_all()
        .map_err(|e| Out::failure(format!("{SAVE_PREFIX}stdin: {e}")))?;
    if text.ends_with('\n') {
        text.pop();
        if text.ends_with('\r') {
            text.pop();
        }
    }
    if text.trim().is_empty() {
        return Err(save_usage_line(&format!("provider {name}: the body is empty")));
    }
    *body = Some(ProviderBodyIn(text));
    Ok(())
}

/// Where `providers save` writes: the running server's store (so every
/// open HTTP tab marks it), else the store opened here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProviderSaver {
    Server,
    Store,
}

impl ProviderSaver {
    fn of(env: &CliEnv) -> Self {
        if env.server {
            Self::Server
        } else {
            Self::Store
        }
    }
}

/// `providers save`: the name checked (a saved entry, else a provider the
/// providers verb lists), then `save(name, body) -> (replaced, bytes)`.
fn provider_save_out(
    env: &CliEnv,
    req: &kludge_tab_http::HeadlessReq,
    json: bool,
    name: &str,
    body: Option<ProviderBodyIn>,
    via: ProviderSaver,
    save: impl FnOnce(&str, &str) -> Result<(bool, usize), String>,
) -> Out {
    let Some(ProviderBodyIn(body)) = body else {
        return Out::failure(format!("{SAVE_PREFIX}the body on stdin was not read"));
    };
    let has_entry = kludge_tab_http::saved_provider_names(&*env.kv)
        .iter()
        .any(|n| n == name);
    if !has_entry {
        match kludge_tab_http::providers_headless(env.kv.clone(), env.rt.clone(), req, "") {
            Err(e) => {
                return Out::failure(format!(
                    "{SAVE_PREFIX}provider {name}: no saved entry, and the providers could not be listed: {e}"
                ));
            }
            Ok(rows) if !rows.iter().any(|r| r.name == name) => {
                return Out::failure(format!("{SAVE_PREFIX}provider {name}: not a provider"));
            }
            Ok(_) => {}
        }
    }
    match save(name, &body) {
        Err(e) => Out::failure(format!("{SAVE_PREFIX}{e}")),
        Ok((replaced, bytes)) => {
            let word = if replaced { "replaced" } else { "saved" };
            let out = Out::data(
                json,
                json!({ "name": name, "saved": true, "replaced": replaced, "bytes": bytes }),
                format!("provider {name}: entry {word} ({bytes} bytes)\n"),
            );
            if via == ProviderSaver::Server {
                out.note("http providers save: through the running server")
            } else {
                out
            }
        }
    }
}

/// A verb with the options every verb reads.
#[derive(Debug, Clone, PartialEq)]
struct Cmd {
    verb: Verb,
    json: bool,
    profile: Option<String>,
    vars: Vec<(String, String)>,
    /// `show` / `send --entry <name>` (8.1).
    entry: Option<String>,
}

impl Cmd {
    /// It reads Valkey (the providers verbs, `send --provider`).
    fn needs_valkey(&self) -> bool {
        matches!(
            self.verb,
            Verb::Providers { .. }
                | Verb::ProviderShow { .. }
                | Verb::ProviderSave { .. }
                | Verb::Send {
                    provider: Some(_),
                    ..
                }
        )
    }
}

/// `kludge http <verb> <args>` parsed (pure).
fn parse_verb(verb: &str, args: &[String]) -> Result<Cmd, Usage> {
    // `hurl ... --run -- <args>`: what follows `--` is hurl's.
    let (args, passed) = match (verb, args.iter().position(|a| a == "--")) {
        ("hurl", Some(i)) => (&args[..i], args[i + 1..].to_vec()),
        _ => (args, Vec::new()),
    };
    let mut a = Args::new(args);
    let common = a.common()?;
    let vars = a
        .values(&["--var"])?
        .into_iter()
        .map(|kv| match kv.split_once('=') {
            Some((k, v)) if !k.trim().is_empty() => Ok((k.trim().to_string(), v.to_string())),
            _ => Err(Usage(format!("--var `{kv}`: KEY=value"))),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let one = |a: Args| -> Result<String, Usage> { Ok(a.positionals(1, 1)?.remove(0)) };
    // `show` / `send --entry <name>` (8.1).
    let mut entry = None;
    if matches!(verb, "show" | "send") {
        entry = match a.value(&["--entry"])? {
            Some(e) if e.trim().is_empty() => {
                return Err(Usage("--entry: a name, not empty".into()));
            }
            e => e.map(|e| e.trim().to_string()),
        };
    }
    let verb = match verb {
        "ls" => Verb::Ls {
            target: a.positionals(0, 1)?.pop().unwrap_or_default(),
        },
        "show" => Verb::Show {
            reveal: a.flag(&["--reveal"]),
            path: one(a)?,
        },
        "export" => {
            let format = match a.value(&["--format"])? {
                None => kludge_tab_http::export::CollectionFormat::Postman,
                Some(f) => kludge_tab_http::export::CollectionFormat::parse(&f)
                    .ok_or_else(|| Usage(format!("--format `{f}`: postman, curl or hurl")))?,
            };
            let out = a.value(&["--out", "-o"])?;
            let force = a.flag(&["--force"]);
            if common.json && out.as_deref().is_none_or(|o| o == "-") {
                return Err(Usage(
                    "--json needs a file (--out <path>): the file itself goes to stdout".into(),
                ));
            }
            if out.as_deref().is_some_and(|o| o.trim().is_empty()) {
                return Err(Usage("--out: a path, or - for stdout".into()));
            }
            Verb::Export {
                collection: one(a)?,
                format,
                out,
                force,
            }
        }
        "entries" => {
            let reveal = a.flag(&["--reveal"]);
            let pos = a.positionals(1, 3)?;
            match pos.as_slice() {
                [d, c, n] if d == "delete" => Verb::EntriesDelete {
                    collection: c.clone(),
                    name: n.clone(),
                },
                [d, ..] if d == "delete" && pos.len() > 1 => {
                    return Err(Usage("entries delete takes <collection> <name>".into()));
                }
                [target] => Verb::Entries {
                    target: target.clone(),
                    reveal,
                },
                [_, extra, ..] => return Err(Usage(format!("unexpected `{extra}`"))),
                [] => return Err(Usage("needs <collection> or <path>".into())),
            }
        }
        "flows" => {
            let reveal = a.flag(&["--reveal"]);
            let dry_run = a.flag(&["--dry-run"]);
            let pos = a.positionals(0, 3)?;
            let verb = match pos.as_slice() {
                [v, c, n] if v == "show" => Verb::FlowShow {
                    collection: c.clone(),
                    name: n.clone(),
                    reveal,
                },
                [v, c, n] if v == "targets" => Verb::FlowTargets {
                    collection: c.clone(),
                    name: n.clone(),
                },
                [v, c, n] if v == "delete" => Verb::FlowDelete {
                    collection: c.clone(),
                    name: n.clone(),
                },
                [v, ..] if matches!(v.as_str(), "show" | "targets" | "delete") => {
                    return Err(Usage(format!("flows {v} takes <collection> <name>")));
                }
                [v] if v == "adopt" => Verb::FlowsAdopt { dry_run },
                [filter] => Verb::Flows {
                    filter: filter.clone(),
                },
                [] => Verb::Flows {
                    filter: String::new(),
                },
                [_, extra, ..] => return Err(Usage(format!("unexpected `{extra}`"))),
            };
            if dry_run && !matches!(verb, Verb::FlowsAdopt { .. }) {
                return Err(Usage("--dry-run goes with flows adopt".into()));
            }
            if reveal && !matches!(verb, Verb::FlowShow { .. }) {
                return Err(Usage("--reveal goes with flows show".into()));
            }
            verb
        }
        "send" => {
            let include = a.flag(&["-i", "--include"]);
            let fail = a.flag(&["--fail", "-f"]);
            let provider = a.value(&["--provider"])?;
            if provider.is_some() && entry.is_some() {
                return Err(Usage(
                    "--provider and --entry both fill the request: give one".into(),
                ));
            }
            let edit = match a
                .value(&["--edit"])
                .map_err(|_| Usage(edit_line(EDIT_TAKES_DASH)))?
            {
                None => Edit::No,
                Some(v) if v == "-" => Edit::Stdin,
                Some(_) => return Err(Usage(edit_line(EDIT_TAKES_DASH))),
            };
            Verb::Send {
                path: one(a)?,
                include,
                fail,
                provider,
                edit,
            }
        }
        "token" => {
            let preset = a.value(&["--preset"])?;
            match (a.positionals(0, 1)?.pop(), preset) {
                (Some(_), Some(_)) => {
                    return Err(Usage(
                        "<path> and --preset are mutually exclusive: give one".into(),
                    ));
                }
                (Some(path), None) => Verb::Token { path },
                (None, Some(prefix)) if !prefix.trim().is_empty() => Verb::TokenPreset {
                    prefix: prefix.trim().to_string(),
                },
                (None, _) => return Err(Usage("needs <path> or --preset <PREFIX>".into())),
            }
        }
        "presets" => {
            a.positionals(0, 0)?;
            Verb::Presets
        }
        "curl" => Verb::Curl { path: one(a)? },
        "code" => {
            let lang = a
                .value(&["--lang", "-l"])?
                .ok_or_else(|| Usage("needs --lang".into()))?;
            let lang = CodeLang::parse(&lang).ok_or_else(|| {
                Usage(format!(
                    "--lang `{lang}`: one of {}",
                    CodeLang::NAMES.join(", ")
                ))
            })?;
            Verb::Code {
                path: one(a)?,
                lang,
            }
        }
        "hurl" => {
            let run = a.flag(&["--run"]);
            let out = a.value(&["-o", "--output"])?;
            if !passed.is_empty() && !run {
                return Err(Usage("hurl's own arguments (after --) need --run".into()));
            }
            Verb::Hurl {
                target: one(a)?,
                out,
                run,
                hurl_args: passed,
            }
        }
        "history" => {
            let n = a.number(&["-n", "--limit"], 20)?;
            let reveal = a.flag(&["--reveal"]);
            let pos = a.positionals(0, usize::MAX)?;
            if pos.first().map(String::as_str) == Some("show") {
                let [_, id] = pos.as_slice() else {
                    return Err(Usage("history show takes one id".into()));
                };
                let id = id
                    .parse()
                    .map_err(|_| Usage(format!("`{id}` is not a history id")))?;
                Verb::HistoryShow { id, reveal }
            } else {
                Verb::History {
                    n,
                    // 7.1: `-` alone reads the query from stdin.
                    query: crate::stdin_query::query_words(&pos)?,
                    reveal,
                }
            }
        }
        "providers" => {
            let pos = a.positionals(0, 3)?;
            match pos.as_slice() {
                [s, name, dash] if s == "save" && dash == "-" => Verb::ProviderSave {
                    name: name.clone(),
                    body: None,
                },
                [s, _, _] if s == "save" => return Err(Usage(SAVE_TAKES_DASH.into())),
                [s, _] if s == "save" => return Err(Usage(SAVE_TAKES_DASH.into())),
                [s] if s == "save" => {
                    return Err(Usage("providers save needs a name and - (the body on stdin)".into()));
                }
                [_, _, extra] => return Err(Usage(format!("unexpected `{extra}`"))),
                [s, name] if s == "show" => Verb::ProviderShow { name: name.clone() },
                [s] if s == "show" => return Err(Usage("providers show needs a name".into())),
                [filter] => Verb::Providers {
                    filter: filter.clone(),
                },
                [] => Verb::Providers {
                    filter: String::new(),
                },
                [_, extra] => return Err(Usage(format!("unexpected `{extra}`"))),
                _ => unreachable!("at most three"),
            }
        }
        other => return Err(Usage(format!("unknown verb `{other}`"))),
    };
    Ok(Cmd {
        verb,
        json: common.json,
        profile: common.profile,
        vars,
        entry,
    })
}

/// What a verb runs against: the store, the runtime, this process's cwd,
/// the config's parts it reads and (providers verbs) a Valkey reader.
pub(crate) struct CliEnv {
    pub kv: Arc<dyn KvStore>,
    pub rt: tokio::runtime::Handle,
    pub cwd: PathBuf,
    pub providers: kludge_config::ProvidersConfig,
    pub history_body_kb: usize,
    /// `[profiles] active`: the profile when `--profile` is not given.
    pub default_profile: String,
    pub valkey: Option<Arc<dyn ValkeyReader>>,
    /// stdout is a terminal: a JSON body is pretty-printed.
    pub tty: bool,
    /// A server runs: `entries delete` goes through it (tests: false).
    pub server: bool,
    /// The store backup `flows adopt` takes first (`tag` -> its path):
    /// [`flows_backup`]; the tests' own.
    pub backup: kludge_tab_http::flows::Backup,
}

impl CliEnv {
    /// The store opened here (no server needed), its config, and a Valkey
    /// reader over the CLI's own Cloud hub when `valkey` (none without the
    /// Cloud addon).
    fn open(rt: tokio::runtime::Handle, valkey: bool) -> color_eyre::Result<Self> {
        let cli = crate::config_cmd::open_store()?;
        let snap =
            crate::config_hub::load_snapshot(&cli.store, &crate::config_hub::Overrides::from_env());
        let cwd = std::env::current_dir()?;
        let kv = cli.kv.clone();
        let reader = if valkey {
            valkey_reader(&kv, &rt, &cwd)
        } else {
            None
        };
        Ok(Self {
            kv,
            rt,
            cwd,
            providers: snap.config.http.providers.clone(),
            history_body_kb: snap.config.http.history_body_kb,
            default_profile: snap.config.profiles.starting_profile().to_string(),
            valkey: reader,
            tty: crate::cli_out::stdout_is_tty(),
            server: crate::server::server_running(),
            backup: flows_backup,
        })
    }

    fn req(&self, cmd: &Cmd) -> HeadlessReq {
        HeadlessReq {
            profile: cmd
                .profile
                .clone()
                .unwrap_or_else(|| self.default_profile.clone()),
            cwd: self.cwd.clone(),
            providers: Some(self.providers.clone()),
            valkey: self.valkey.clone(),
            vars: cmd.vars.clone(),
            history_body_kb: Some(self.history_body_kb),
            entry: cmd.entry.clone(),
        }
    }
}

/// The providers' Valkey for this process: the Cloud tab's reader over a
/// hub of its own (the server's pool is not reachable from here).
#[cfg(feature = "tab-cloud")]
fn valkey_reader(
    kv: &Arc<dyn KvStore>,
    rt: &tokio::runtime::Handle,
    cwd: &std::path::Path,
) -> Option<Arc<dyn ValkeyReader>> {
    let hub = kludge_tab_cloud::hub::CloudHub::new(kv.clone());
    let ctx = kludge_tab_api::SessionCtx::new(cwd.to_path_buf(), String::new());
    Some(Arc::new(crate::valkey_reader::CloudValkeyReader::new(
        hub,
        kv.clone(),
        rt.clone(),
        ctx,
    )))
}

/// Without the Cloud addon there is no reader: the providers verbs say
/// `(needs the Cloud addon)`.
#[cfg(not(feature = "tab-cloud"))]
fn valkey_reader(
    _kv: &Arc<dyn KvStore>,
    _rt: &tokio::runtime::Handle,
    _cwd: &std::path::Path,
) -> Option<Arc<dyn ValkeyReader>> {
    None
}

/// `kludge http <verb> <args>` over `env`: parsed, run, printed into an
/// [`Out`] (a usage error is exit 2 with the verb's help). `run` does the
/// same in two steps, so a usage error answers before the store opens.
#[cfg(test)]
pub(crate) fn run_verb(env: &CliEnv, args: &[String]) -> Out {
    run_verb_in(env, args, &mut crate::stdin_query::tests::Piped::new(""))
}

/// [`run_verb`] with `stdin` as the process's stdin (`send --edit -`).
#[cfg(test)]
pub(crate) fn run_verb_in(
    env: &CliEnv,
    args: &[String],
    stdin: &mut dyn crate::stdin_query::QueryInput,
) -> Out {
    let verb = args.first().map(String::as_str).unwrap_or("");
    if verb == "import" && args[1..].iter().any(|a| is_url(a)) {
        // `import <url>`, saved straight into `env`'s store (no server).
        let cmd = match parse_url_import(&args[1..]) {
            Ok(c) => c,
            Err(u) => return usage(verb, u),
        };
        let auth = match url_auth(&cmd, stdin) {
            Ok(a) => a,
            Err(out) => return out,
        };
        return import_url_out(env, &cmd, &auth, |env, text, def, src| {
            kludge_tab_http::import::import_spec(&env.kv, text, def, src)
                .map(|r| (crate::server::spec_wire(r), false))
        });
    }
    if verb == "import" {
        // `import --curl`, saved straight into `env`'s store (no server).
        let cmd = match parse_curl_import(args.get(1..).unwrap_or(&[])) {
            Ok(c) => c,
            Err(u) => return usage(verb, u),
        };
        let text = match curl_text(&cmd.source, || Ok(String::new())) {
            Ok(t) => t,
            Err(out) => return out,
        };
        return curl_import_out(&cmd, &text, |text, opts, dry| {
            let opts = with_profile(opts, &env.default_profile);
            import_curl_matched(&env.kv, text, &opts, dry).map(|d| (d, false))
        });
    }
    match parse_verb(verb, args.get(1..).unwrap_or(&[])) {
        Ok(mut cmd) => match resolve_edit(&mut cmd, stdin)
            .and_then(|()| resolve_provider_body(&mut cmd, stdin))
        {
            Ok(()) => exec(env, cmd),
            Err(out) => out,
        },
        Err(u) => usage(verb, u),
    }
}

/// The stderr line of a history verb that masked something.
const HISTORY_MASKED_NOTE: &str = "http history: secret values masked (--reveal shows them)";

/// Run a parsed verb.
fn exec(env: &CliEnv, cmd: Cmd) -> Out {
    let (kv, rt) = (env.kv.clone(), env.rt.clone());
    let json = cmd.json;
    let req = env.req(&cmd);
    let fail = |verb: &str, e: String| Out::failure(format!("http {verb}: {e}"));
    match cmd.verb {
        Verb::Ls { target } => match kludge_tab_http::list_headless(kv, rt, &target) {
            Err(e) => fail("ls", e),
            Ok(rows) => {
                let text = table(
                    &rows
                        .iter()
                        .map(|r| vec![r.method.clone(), r.path.clone(), r.url.clone()])
                        .collect::<Vec<_>>(),
                );
                let empty = rows.is_empty();
                let out = Out::data(json, json!(rows), text);
                if empty {
                    out.note("http ls: no requests")
                } else {
                    out
                }
            }
        },
        Verb::Show { path, reveal } => {
            match kludge_tab_http::show_headless(kv, rt, &req, &path, reveal) {
                Err(e) => fail("show", e),
                Ok(s) => {
                    let mut text = format!("{} {}\n", s.method, s.url);
                    for (k, v) in &s.headers {
                        text.push_str(&format!("{k}: {v}\n"));
                    }
                    if !s.body.is_empty() {
                        text.push('\n');
                        text.push_str(&s.body);
                        if !s.body.ends_with('\n') {
                            text.push('\n');
                        }
                    }
                    let mut out = Out::data(json, json!(s), text);
                    if let Some(e) = &s.entry {
                        out = out.note(format!("entry {e} applied (its vars, body, headers)"));
                    }
                    if let Some(p) = &s.preset {
                        out = out.note(format!(
                            "auth: token preset {p} (kludge http token {path} prints its token)"
                        ));
                    }
                    if s.masked {
                        out = out.note(format!(
                            "profile {}: secret values masked (--reveal shows them)",
                            s.profile
                        ));
                    }
                    out
                }
            }
        }
        Verb::Send {
            path,
            include,
            fail: fail_non_2xx,
            provider,
            edit,
        } => {
            let edit = match edit {
                Edit::No => None,
                Edit::Read(e) => Some(e),
                // `run` / `run_verb` read it first; never sent unread.
                Edit::Stdin => return edit_error(EDIT_STDIN_UNREAD),
            };
            match kludge_tab_http::send_edited_headless(
                kv,
                rt,
                &req,
                &path,
                provider.as_deref(),
                edit.as_ref(),
            ) {
                Err(SendError::Edit(p)) => edit_error(&p),
                Err(SendError::Send(e)) => fail("send", e),
                Ok(o) => {
                    let mut out = send_out(&o, json, include, fail_non_2xx, env.tty);
                    if let Some(e) = &edit {
                        out.notes.insert(0, edited_note(e));
                    }
                    out
                }
            }
        }
        Verb::Token { path } => match kludge_tab_http::token_headless(kv, rt, &req, &path) {
            Err(e) => fail("token", e),
            Ok(t) => Out::data(json, json!(t), format!("{}\n", t.token)),
        },
        Verb::TokenPreset { prefix } => {
            match kludge_tab_http::token_preset_headless(kv, rt, &req, &prefix) {
                Err(e) => fail("token", e),
                Ok(t) => Out::data(json, json!(t), format!("{}\n", t.token)),
            }
        }
        Verb::Presets => match kludge_tab_http::presets_headless(kv, rt, &req) {
            Err(e) => fail("presets", e),
            Ok(list) => presets_out(&list, &req.profile, json),
        },
        Verb::Curl { path } => {
            match kludge_tab_http::export_headless(kv, rt, &req, &path, ExportFormat::Curl) {
                Err(e) => fail("curl", e),
                Ok(c) => {
                    let c = c.text;
                    Out::data(json, json!({ "command": c }), with_newline(c.clone()))
                }
            }
        }
        Verb::Hurl {
            target,
            out,
            run,
            hurl_args,
        } => hurl_out(env, &req, json, &target, out, run, &hurl_args),
        Verb::Code { path, lang } => {
            match kludge_tab_http::export_headless(kv, rt, &req, &path, ExportFormat::Code(lang)) {
                Err(e) => fail("code", e),
                Ok(kludge_tab_http::Exported { text: c, .. }) => Out::data(
                    json,
                    json!({ "lang": format!("{lang:?}").to_lowercase(), "code": c }),
                    with_newline(c.clone()),
                ),
            }
        }
        Verb::History { n, query, reveal } => {
            let rows = kludge_tab_http::history_headless(&*kv, n, &query, reveal);
            let masked = rows.iter().any(|r| r.masked);
            let text = table(
                &rows
                    .iter()
                    .map(|r| {
                        vec![
                            r.id.to_string(),
                            r.time.clone(),
                            r.method.clone(),
                            r.status.to_string(),
                            format!("{}ms", r.elapsed_ms),
                            r.url.clone(),
                            r.request.clone().unwrap_or_default(),
                        ]
                    })
                    .collect::<Vec<_>>(),
            );
            let empty = rows.is_empty();
            let mut out = Out::data(json, json!(rows), text);
            if masked {
                out = out.note(HISTORY_MASKED_NOTE);
            }
            if empty {
                out.note("http history: no sends")
            } else {
                out
            }
        }
        Verb::HistoryShow { id, reveal } => {
            match kludge_tab_http::history_entry_headless(&*kv, id, reveal) {
                None => Out::failure(format!("http history: no entry {id}")),
                Some(d) => {
                    let r = &d.row;
                    let mut text = format!(
                        "{} {}  ({}{}{})\n",
                        r.method,
                        r.url,
                        r.time,
                        r.request
                            .as_deref()
                            .map(|n| format!(", {n}"))
                            .unwrap_or_default(),
                        r.profile
                            .as_deref()
                            .map(|p| format!(", profile {p}"))
                            .unwrap_or_default(),
                    );
                    for (k, v) in &d.request_headers {
                        text.push_str(&format!("{k}: {v}\n"));
                    }
                    if !d.request_body.is_empty() {
                        text.push('\n');
                        text.push_str(&with_newline(d.request_body.clone()));
                    }
                    text.push_str(&format!(
                        "\nHTTP {} {}  {} ms  {} B\n",
                        r.status, d.status_text, r.elapsed_ms, r.size_bytes
                    ));
                    for (k, v) in &d.response_headers {
                        text.push_str(&format!("{k}: {v}\n"));
                    }
                    text.push('\n');
                    text.push_str(&with_newline(d.body.clone()));
                    let mut out = Out::data(json, json!(d), text);
                    if r.masked {
                        out = out.note(HISTORY_MASKED_NOTE);
                    }
                    if d.body_cut {
                        out.note("http history: the body was cut at [http] history_body_kb")
                    } else {
                        out
                    }
                }
            }
        }
        Verb::Providers { filter } => {
            match kludge_tab_http::providers_headless(kv, rt, &req, &filter) {
                Err(e) => fail("providers", e),
                Ok(rows) => {
                    let text = table(
                        &rows
                            .iter()
                            .map(|r| {
                                vec![
                                    r.name.clone(),
                                    if r.saved {
                                        "saved".into()
                                    } else {
                                        String::new()
                                    },
                                ]
                            })
                            .collect::<Vec<_>>(),
                    );
                    Out::data(json, json!(rows), text)
                }
            }
        }
        Verb::ProviderShow { name } => {
            match kludge_tab_http::provider_body_headless(kv, rt, &req, &name) {
                Err(e) => fail("providers", e),
                Ok(b) => {
                    let note = format!("provider {}: body from the {}", b.name, b.source);
                    Out::data(json, json!(b), with_newline(b.body.clone())).note(note)
                }
            }
        }
        Verb::ProviderSave { name, body } => {
            let via = ProviderSaver::of(env);
            provider_save_out(env, &req, json, &name, body, via, |name, body| match via {
                ProviderSaver::Server => crate::client::http_provider_save(name, body)
                    .map(|(replaced, bytes)| (replaced, bytes as usize))
                    .map_err(|e| e.to_string()),
                ProviderSaver::Store => {
                    kludge_tab_http::store_provider_entry(&*env.kv, name, body)
                        .map(|d| (d.replaced, d.bytes))
                }
            })
        }
        Verb::Export {
            collection,
            format,
            out,
            force,
        } => export_out(env, &req, json, &collection, format, out, force),
        Verb::Entries { target, reveal } => {
            match kludge_tab_http::entries_headless(kv, rt, &target) {
                Err(e) => Out::failure(format!("{ENTRIES_PREFIX}{e}")),
                Ok(list) => {
                    let value: Vec<serde_json::Value> =
                        list.iter().map(|e| e.json(reveal)).collect();
                    let text: String = list.iter().map(|e| format!("{}\n", e.row(reveal))).collect();
                    let masked = !reveal && list.iter().any(|e| e.has_secrets());
                    let out = Out::data(json, json!(value), text);
                    if masked {
                        out.note("http entries: secret values masked (--reveal shows them)")
                    } else {
                        out
                    }
                }
            }
        }
        v @ (Verb::Flows { .. }
        | Verb::FlowShow { .. }
        | Verb::FlowTargets { .. }
        | Verb::FlowDelete { .. }
        | Verb::FlowsAdopt { .. }) => flows_out(env, v, json),
        Verb::EntriesDelete { collection, name } => {
            let done = if env.server {
                crate::client::http_entry_delete(&collection, &name).map_err(|e| e.to_string())
            } else {
                kludge_tab_http::entries::delete(&*env.kv, &collection, &name)
                    .map(|e| (e.collection, e.name))
            };
            match done {
                Err(e) => Out::failure(format!("{ENTRIES_PREFIX}{e}")),
                Ok((collection, entry)) => Out::data(
                    json,
                    json!({ "collection": collection, "entry": entry, "deleted": true }),
                    String::new(),
                )
                .note(format!(
                    "http entries: deleted entry {entry} from {collection}{}",
                    if env.server {
                        " (through the running server)"
                    } else {
                        ""
                    }
                )),
            }
        }
    }
}

/// The start of every `http entries` failure line (exit 1).
const ENTRIES_PREFIX: &str = "kludge: http entries: ";

/// The start of every `http flows` failure line (exit 1).
const FLOWS_PREFIX: &str = "kludge: http flows: ";

/// The store backup `flows adopt` takes first (installed into
/// `kludge_tab_http::flows` by `main`): `kludge.db.pre-<tag>` beside the
/// store, under its key, every older backup kept (`kludge db backup`'s
/// path; an upgrade's `--keep 2` prunes later).
pub(crate) fn flows_backup(tag: &str) -> Result<String, String> {
    let db = kludge_storage::default_db_path();
    kludge_storage::upgrade::backup(&db, &*kludge_storage::key::provider(), tag, usize::MAX)
        .map(|b| b.path.display().to_string())
}

/// `http flows ...` (8.9).
fn flows_out(env: &CliEnv, verb: Verb, json: bool) -> Out {
    use kludge_tab_http::flows;
    let fail = |e: String| Out::failure(format!("{FLOWS_PREFIX}{e}"));
    match verb {
        Verb::Flows { filter } => {
            let list = flows::list(&*env.kv, &filter);
            let rows: Vec<Vec<String>> = list
                .iter()
                .map(|f| {
                    vec![
                        f.name.clone(),
                        f.collection.clone(),
                        f.flowid.clone().unwrap_or_else(|| "-".into()),
                        if f.targets.is_empty() {
                            "(no request it fills)".to_string()
                        } else {
                            f.targets.join(", ")
                        },
                    ]
                })
                .collect();
            Out::data(json, json!(list), table(&rows))
        }
        Verb::FlowShow {
            collection,
            name,
            reveal,
        } => match flows::show(&*env.kv, &collection, &name, reveal) {
            Err(e) => fail(e),
            Ok(v) => {
                let masked = v["masked"].as_bool().unwrap_or(false);
                let (_, e) = match flows::find(&*env.kv, &collection, &name) {
                    Ok(x) => x,
                    Err(e) => return fail(e),
                };
                let mut text = format!("{}\n", e.row(reveal));
                for t in v["targets"].as_array().into_iter().flatten() {
                    text.push_str(&format!("  fills {}\n", t.as_str().unwrap_or("")));
                }
                let out = Out::data(json, v, text);
                if masked {
                    out.note("http flows: secret values masked (--reveal shows them)")
                } else {
                    out
                }
            }
        },
        Verb::FlowTargets { collection, name } => {
            match flows::targets(&*env.kv, &collection, &name) {
                Err(e) => fail(e),
                Ok(list) => {
                    let rows: Vec<Vec<String>> = list
                        .iter()
                        .map(|t| vec![t.method.clone(), t.path.clone(), t.url.clone()])
                        .collect();
                    Out::data(json, json!(list), table(&rows))
                }
            }
        }
        Verb::FlowDelete { collection, name } => {
            let done = if env.server {
                crate::client::http_entry_delete(&collection, &name).map_err(|e| e.to_string())
            } else {
                flows::find(&*env.kv, &collection, &name).and_then(|(c, e)| {
                    kludge_tab_http::entries::delete(&*env.kv, &c.name, &e.name)
                        .map(|e| (e.collection, e.name))
                })
            };
            match done {
                Err(e) => fail(e),
                Ok((collection, flow)) => Out::data(
                    json,
                    json!({ "collection": collection, "flow": flow, "deleted": true }),
                    String::new(),
                )
                .note(format!(
                    "http flows: deleted flow {flow} from {collection}{}",
                    if env.server {
                        " (through the running server)"
                    } else {
                        ""
                    }
                )),
            }
        }
        Verb::FlowsAdopt { dry_run } => {
            let done = if env.server && !dry_run {
                crate::client::http_flows_adopt().map_err(|e| e.to_string())
            } else {
                let tag = flows::backup_tag();
                let backup = env.backup;
                flows::adopt(&env.kv, dry_run, &|| backup(&tag))
            };
            match done {
                Err(e) => fail(e),
                Ok(r) => adopt_out(&r, json, env.server && !dry_run),
            }
        }
        _ => fail("not a flows verb".into()),
    }
}

/// `flows adopt`'s output: a line per request (`moved` / `would move` /
/// `skipped ... - why`), then the summary on stderr.
fn adopt_out(r: &kludge_tab_http::flows::AdoptReport, json: bool, via_server: bool) -> Out {
    let verb = if r.dry_run { "would move" } else { "moved" };
    let mut text = String::new();
    for m in &r.moved {
        text.push_str(&format!(
            "{verb} {} -> flow {} of {} (fills {})\n",
            m.request, m.flow, m.collection, m.target
        ));
    }
    for m in &r.skipped {
        text.push_str(&format!(
            "skipped {}: {}\n",
            m.request,
            m.why.as_deref().unwrap_or("")
        ));
    }
    let mut out = Out::data(json, json!(r), text).note(format!("http flows adopt: {}", r.line()));
    if r.dry_run {
        out = out.note("http flows adopt: dry run, nothing changed");
    } else if via_server {
        out = out.note("http flows adopt: through the running server");
    }
    out
}

/// The start of every `http export` failure line (exit 1).
const EXPORT_PREFIX: &str = "kludge: http export: ";

/// `http export`: the collection's safe copy as `format`, on stdout (`out`
/// none or `-`) or written to `out` (relative to the cwd): a temp file in
/// the same directory, 0644, renamed into place with `force`, else
/// hard-linked (never over an existing file, even racing). The stderr
/// line `exported <c>: N requests, F folders, E entries -> <path>` for a
/// file; `--json` (a file only) the counts and names.
fn export_out(
    env: &CliEnv,
    req: &HeadlessReq,
    json: bool,
    collection: &str,
    format: kludge_tab_http::export::CollectionFormat,
    out: Option<String>,
    force: bool,
) -> Out {
    let x = match kludge_tab_http::export::export_collection_headless(
        env.kv.clone(),
        env.rt.clone(),
        req,
        collection,
        format,
    ) {
        Ok(x) => x,
        Err(e) => return Out::failure(format!("{EXPORT_PREFIX}{e}")),
    };
    let Some(given) = out.filter(|o| o != "-") else {
        return Out {
            stdout: x.text,
            ..Out::default()
        };
    };
    let path = env.cwd.join(&given);
    if path.exists() && !force {
        return Out::failure(format!("{EXPORT_PREFIX}{given} exists (--force overwrites)"));
    }
    if let Err(e) = write_export(&path, &x.text, force) {
        return match e.kind() {
            std::io::ErrorKind::AlreadyExists => {
                Out::failure(format!("{EXPORT_PREFIX}{given} exists (--force overwrites)"))
            }
            _ => Out::failure(format!("{EXPORT_PREFIX}{given}: {e}")),
        };
    }
    let value = json!({
        "collection": x.collection,
        "format": format.name(),
        "path": path.to_string_lossy(),
        "requests": x.requests,
        "folders": x.folders,
        "entries": x.entries,
        "vars": x.vars,
        "secrets_omitted": x.secrets_omitted,
    });
    let line = format!(
        "exported {}: {} requests, {} folders, {} entries -> {given}",
        x.collection, x.requests, x.folders, x.entries
    );
    Out::data(json, value, String::new()).note(line)
}

/// `text` into `path`: a temp file beside it (0644), then renamed over it
/// (`force`) or hard-linked into place (an existing `path` is
/// `AlreadyExists`, whoever made it); the temp file removed either way.
fn write_export(path: &std::path::Path, text: &str, force: bool) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    let stem = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "export".into());
    let tmp = dir.join(format!(".{stem}.kludge-export-{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let result = (|| {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        // The umask may have narrowed it.
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644))?;
        if force {
            std::fs::rename(&tmp, path)
        } else {
            std::fs::hard_link(&tmp, path)
        }
    })();
    let _ = std::fs::remove_file(&tmp);
    result
}

/// `http hurl`: the file on stdout, or written to `out` (relative to the
/// cwd); with `run`, `hurl --test` on it (its report on stderr, exit 1
/// when hurl fails). The warnings (what had no hurl form) go to stderr.
fn hurl_out(
    env: &CliEnv,
    req: &HeadlessReq,
    json: bool,
    target: &str,
    out: Option<String>,
    run: bool,
    hurl_args: &[String],
) -> Out {
    let (kv, rt) = (env.kv.clone(), env.rt.clone());
    let out = out.map(|o| env.cwd.join(o));
    let fail = |e: String| Out::failure(format!("http hurl: {e}"));
    if run {
        return match kludge_tab_http::hurl_run_headless(
            kv,
            rt,
            req,
            target,
            out.as_deref(),
            hurl_args,
        ) {
            Err(e) => fail(e),
            Ok(r) => {
                let mut o = Out::data(json, json!(r), String::new());
                o.notes.extend(r.warnings.iter().cloned());
                if r.kept {
                    o.notes
                        .push(format!("http hurl: wrote {}", r.file.display()));
                }
                if r.exit_code != 0 {
                    o.notes
                        .push(format!("http hurl: hurl exited {}", r.exit_code));
                    o.failed = true;
                }
                o
            }
        };
    }
    match kludge_tab_http::export_headless(kv, rt, req, target, ExportFormat::Hurl) {
        Err(e) => fail(e),
        Ok(x) => {
            let value = json!({
                "target": target,
                "file": out,
                "text": x.text,
                "warnings": x.warnings,
            });
            let mut o = match &out {
                None => Out::data(json, value, x.text.clone()),
                Some(p) => {
                    if let Err(e) = std::fs::write(p, &x.text) {
                        return fail(format!("{}: {e}", p.display()));
                    }
                    Out::data(json, value, String::new())
                }
            };
            o.notes.extend(x.warnings);
            if let Some(p) = &out {
                o.notes.push(format!("http hurl: wrote {}", p.display()));
            }
            o
        }
    }
}

/// `s`, ending in a newline.
/// `http presets`: `PREFIX  grant  host  expiry` a line each (`-` for an
/// unknown cell), the JSON array; a preset that does not resolve is a
/// stderr note naming the key it needs.
fn presets_out(list: &[kludge_tab_http::PresetInfo], profile: &str, json: bool) -> Out {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let dash = |s: &str| {
        if s.is_empty() {
            "-".to_string()
        } else {
            s.to_string()
        }
    };
    let rows: Vec<Vec<String>> = list
        .iter()
        .map(|p| {
            let expiry = match p.expires_at - now {
                _ if p.expires_at == 0 => "-".to_string(),
                left if left >= 60 => format!("cached, {}m left", left / 60),
                left => format!("cached, {}s left", left.max(0)),
            };
            vec![p.prefix.clone(), dash(&p.grant), dash(&p.host), expiry]
        })
        .collect();
    let mut out = Out::data(json, json!(list), table(&rows));
    for p in list {
        if let Some(why) = &p.problem {
            out = out.note(format!("http presets: {why}"));
        }
    }
    if list.is_empty() {
        out = out.note(format!(
            "http presets: profile {profile} defines no token preset (add <PREFIX>_OAUTH_CLIENT_ID)"
        ));
    }
    out
}

fn with_newline(mut s: String) -> String {
    if !s.ends_with('\n') {
        s.push('\n');
    }
    s
}

/// `send`'s output: the status line and the checks on stderr; the body
/// on stdout (pretty JSON on a terminal, else as received), the status
/// line and headers before it with `-i`. Exit 1: a check failed, or a
/// non-2xx with `--fail`.
fn send_out(
    o: &kludge_tab_http::SendOutcome,
    json: bool,
    include: bool,
    fail_non_2xx: bool,
    tty: bool,
) -> Out {
    let status = format!(
        "HTTP {} {}  {} ms  {} B",
        o.status, o.status_text, o.elapsed_ms, o.size_bytes
    );
    let mut text = String::new();
    if include {
        text.push_str(&status);
        text.push('\n');
        for (k, v) in &o.headers {
            text.push_str(&format!("{k}: {v}\n"));
        }
        text.push('\n');
    }
    match (&o.pretty, tty) {
        (Some(p), true) => text.push_str(&with_newline(p.clone())),
        (_, true) => text.push_str(&with_newline(o.body.clone())),
        (_, false) => text.push_str(&o.body),
    }
    let mut out = Out::data(json, json!(o), text);
    out.notes.extend(o.provider.iter().cloned());
    out.notes.extend(o.notes.iter().cloned());
    if !include || json {
        // With `-i` the status line is on stdout already.
        out.notes.push(status);
    }
    for c in &o.checks {
        let mark = if c.pass { "ok" } else { "x " };
        let detail = if c.detail.is_empty() {
            String::new()
        } else {
            format!("  {}", c.detail)
        };
        out.notes.push(format!("{mark} {}{detail}", c.line));
    }
    let failed_checks = o.checks.iter().filter(|c| !c.pass).count();
    if failed_checks > 0 {
        out.notes
            .push(format!("http send: {failed_checks} check(s) failed"));
        out.failed = true;
    }
    if fail_non_2xx && !(200..300).contains(&o.status) {
        out.notes.push(format!("http send: {} (--fail)", o.status));
        out.failed = true;
    }
    out
}

/// `<target> [--data f] [--env p] [--report out] [--iterations n]
/// [--delay ms] [--bail]`; paths stay relative to this process's cwd.
fn parse_run(
    args: &[String],
) -> color_eyre::Result<(kludge_tab_http::HeadlessRun, Option<PathBuf>)> {
    let mut opts = kludge_tab_http::HeadlessRun {
        cwd: std::env::current_dir()?,
        iterations: 1,
        ..kludge_tab_http::HeadlessRun::default()
    };
    let mut report = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = |flag: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| eyre!("http run: {flag} needs a value"))
        };
        match a.as_str() {
            "--data" => opts.data = Some(PathBuf::from(value("--data")?)),
            "--env" | "--profile" => opts.profile = value("--env")?,
            "--report" => report = Some(opts.cwd.join(value("--report")?)),
            "--iterations" | "-n" => {
                let v = value("--iterations")?;
                opts.iterations = v
                    .parse()
                    .ok()
                    .filter(|n| *n >= 1)
                    .ok_or_else(|| eyre!("http run: --iterations `{v}`: a number >= 1"))?;
            }
            "--delay" => {
                let v = value("--delay")?;
                opts.delay_ms = v
                    .parse()
                    .map_err(|_| eyre!("http run: --delay `{v}`: milliseconds"))?;
            }
            "--bail" => opts.bail = true,
            s if s.starts_with('-') => return Err(eyre!("http run: unknown flag `{s}`")),
            s if opts.target.is_empty() => opts.target = s.to_string(),
            s => return Err(eyre!("http run: one collection or folder (also got `{s}`)")),
        }
    }
    if opts.target.is_empty() {
        return Err(eyre!("http run: needs a collection (or collection/folder)"));
    }
    Ok((opts, report))
}

/// Run `opts` against `kv`, print the steps, write `report`; the exit
/// code (0 = every step passed).
fn execute_run(
    kv: Arc<dyn KvStore>,
    rt: tokio::runtime::Handle,
    opts: &kludge_tab_http::HeadlessRun,
    report: Option<&std::path::Path>,
) -> color_eyre::Result<i32> {
    let out = kludge_tab_http::run_headless(kv, rt, opts).map_err(|e| eyre!("http run: {e}"))?;
    print!("{}", out.text());
    if let Some(path) = report {
        std::fs::write(path, out.report_for(path))
            .map_err(|e| eyre!("http run: report {}: {e}", path.display()))?;
        eprintln!("report: {}", path.display());
    }
    Ok(out.exit_code())
}

/// `import --curl <cmd|-> [--collection c] [--folder a/b] [--name n]
/// [--replace] [--dry-run] [--json]` parsed (pure: `-` is kept as the
/// source, read by the caller).
#[derive(Debug, Clone, PartialEq)]
struct CurlCmd {
    /// The command, or `-` for stdin.
    source: String,
    /// Checked ([`CurlImportOpts::checked`]).
    opts: CurlImportOpts,
    dry_run: bool,
    json: bool,
}

fn parse_curl_import(args: &[String]) -> Result<CurlCmd, Usage> {
    let mut a = Args::new(args);
    let json = a.flag(&["--json"]);
    let dry_run = a.flag(&["--dry-run"]);
    let replace = a.flag(&["--replace"]);
    if a.flag(&["--link"]) {
        return Err(Usage("--link is for a Bruno folder, not --curl".into()));
    }
    let source = a
        .value(&["--curl"])?
        .ok_or_else(|| Usage("needs --curl <cmd|->".into()))?;
    let opts = CurlImportOpts {
        collection: a.value(&["--collection"])?,
        folder: a.value(&["--folder"])?,
        name: a.value(&["--name"])?,
        replace,
        entry: a.value(&["--entry"])?,
        profile: a.value(&["--profile", "--env"])?,
    }
    .checked()
    .map_err(Usage)?;
    a.positionals(0, 0)?;
    if source != "-" && !is_curl_command(&source) {
        return Err(Usage("--curl: the command starts with `curl`".into()));
    }
    Ok(CurlCmd {
        source,
        opts,
        dry_run,
        json,
    })
}

/// `import <url>`'s auth as parsed: none, a preset, or `--token -` (not
/// read yet).
#[derive(Debug, Clone, PartialEq)]
enum UrlAuthArg {
    None,
    Preset(String),
    TokenStdin,
}

/// `kludge http import <url> ...` parsed.
#[derive(Debug, Clone, PartialEq)]
struct UrlCmd {
    url: String,
    auth: UrlAuthArg,
    json: bool,
    profile: Option<String>,
}

/// `--token` was given something other than `-`.
const TOKEN_TAKES_DASH: &str = "--token takes only - (one line of stdin; never the token in argv)";

/// Stdin is a terminal: the token is never prompted for.
pub(crate) const TOKEN_STDIN_IS_TERMINAL: &str =
    "kludge: --token - reads the token from stdin, which is a terminal";

/// Stdin held no token.
pub(crate) const TOKEN_EMPTY: &str = "kludge: the token is empty";

/// Whether `arg` is a link (the URL import).
fn is_url(arg: &str) -> bool {
    kludge_tab_http::import::url::is_url(arg)
}

fn parse_url_import(args: &[String]) -> Result<UrlCmd, Usage> {
    let mut a = Args::new(args);
    let common = a.common()?;
    if a.flag(&["--link"]) {
        return Err(Usage("--link is for a Bruno folder, not a URL".into()));
    }
    let preset = a.value(&["--preset"])?;
    let token = a
        .value(&["--token"])
        .map_err(|_| Usage(TOKEN_TAKES_DASH.into()))?;
    let url = a.positionals(1, 1)?.remove(0);
    if !is_url(&url) {
        return Err(Usage(format!("`{url}` is not an http:// or https:// URL")));
    }
    let auth = match (preset, token) {
        (Some(_), Some(_)) => {
            return Err(Usage(
                "--preset and --token are mutually exclusive: give one".into(),
            ));
        }
        (None, Some(t)) if t == "-" => UrlAuthArg::TokenStdin,
        (None, Some(_)) => return Err(Usage(TOKEN_TAKES_DASH.into())),
        (Some(p), None) if p.trim().is_empty() => {
            return Err(Usage("--preset needs a <PREFIX>".into()));
        }
        (Some(p), None) => UrlAuthArg::Preset(p.trim().to_string()),
        (None, None) => UrlAuthArg::None,
    };
    Ok(UrlCmd {
        url: url.trim().to_string(),
        auth,
        json: common.json,
        profile: common.profile,
    })
}

/// `--token -`'s token: the first line of stdin, trimmed; a terminal is
/// refused (never waited on), an empty one too (exit 2).
fn read_token(input: &mut dyn crate::stdin_query::QueryInput) -> Result<String, Out> {
    let line = |l: &str| Out {
        notes: vec![l.to_string()],
        usage: true,
        ..Out::default()
    };
    if input.is_tty() {
        return Err(line(TOKEN_STDIN_IS_TERMINAL));
    }
    let text = input
        .read_all()
        .map_err(|e| line(&format!("kludge: read the token from stdin: {e}")))?;
    let t = text.lines().next().unwrap_or("").trim().to_string();
    if t.is_empty() {
        return Err(line(TOKEN_EMPTY));
    }
    Ok(t)
}

/// The prefix of every `import <url>` failure line.
const URL_IMPORT_PREFIX: &str = "kludge: http import: ";

/// `kludge http import <url> ...`: parse (a usage error answers first),
/// the token from stdin, then fetch here and store - through the running
/// server when there is one.
fn import_url_cli(rt: tokio::runtime::Handle, args: &[String]) -> i32 {
    let cmd = match parse_url_import(args) {
        Ok(c) => c,
        Err(u) => return usage("import", u).emit(),
    };
    let auth = match url_auth(&cmd, &mut crate::stdin_query::RealStdin) {
        Ok(a) => a,
        Err(out) => return out.emit(),
    };
    let env = match CliEnv::open(rt, false) {
        Ok(e) => e,
        Err(e) => return Out::failure(format!("{URL_IMPORT_PREFIX}{e}")).emit(),
    };
    // The server's first-start work (profile seeding), as the other
    // imports do: the fetch reads the profile's connection settings.
    if !crate::server::server_running() {
        for line in EnvStore::new(env.kv.clone()).prepare() {
            eprintln!("kludge: {line}");
        }
    }
    import_url_out(&env, &cmd, &auth, save_spec).emit()
}

/// The auth `cmd` asks for (`--token -` read from `input`).
fn url_auth(
    cmd: &UrlCmd,
    input: &mut dyn crate::stdin_query::QueryInput,
) -> Result<kludge_tab_http::UrlAuth, Out> {
    Ok(match &cmd.auth {
        UrlAuthArg::None => kludge_tab_http::UrlAuth::None,
        UrlAuthArg::Preset(p) => kludge_tab_http::UrlAuth::Preset(p.clone()),
        UrlAuthArg::TokenStdin => kludge_tab_http::UrlAuth::Token(read_token(input)?),
    })
}

/// Store a fetched definition: through the running server (it writes
/// before it replies), else into the store here. The flag says which.
fn save_spec(
    env: &CliEnv,
    text: &str,
    definition: &str,
    source: &str,
) -> Result<(kludge_ipc::UrlImported, bool), String> {
    if crate::server::server_running() {
        let done = crate::client::http_url_import(kludge_ipc::UrlImport {
            text: text.to_string(),
            definition: definition.to_string(),
            source: source.to_string(),
        })
        .map_err(|e| e.to_string())?;
        return Ok((done, true));
    }
    kludge_tab_http::import::import_spec(&env.kv, text, definition, source)
        .map(|r| (crate::server::spec_wire(r), false))
}

/// What `import <url>` prints: the fetch (exit 3 on a 401 / 403, exit 1
/// on anything else), then what `save` did - the summary line on stdout,
/// or with `--json` `{collection, source, definition, created, requests,
/// added, updated, removed, kept, paths}`.
fn import_url_out(
    env: &CliEnv,
    cmd: &UrlCmd,
    auth: &kludge_tab_http::UrlAuth,
    save: impl FnOnce(&CliEnv, &str, &str, &str) -> Result<(kludge_ipc::UrlImported, bool), String>,
) -> Out {
    use kludge_tab_http::import::url::FetchError;
    let req = HeadlessReq {
        profile: cmd
            .profile
            .clone()
            .unwrap_or_else(|| env.default_profile.clone()),
        cwd: env.cwd.clone(),
        ..HeadlessReq::default()
    };
    let fetched = match kludge_tab_http::fetch_definition_headless(
        env.kv.clone(),
        env.rt.clone(),
        &req,
        &cmd.url,
        auth,
    ) {
        Ok(f) => f,
        Err(e @ FetchError::NeedsAuth { .. }) => {
            return Out::needs_auth(format!("{URL_IMPORT_PREFIX}{}", e.line()));
        }
        Err(e) => return Out::failure(format!("{URL_IMPORT_PREFIX}{}", e.line())),
    };
    match save(env, &fetched.text, &fetched.definition, &cmd.url) {
        Err(e) => Out::failure(format!("{URL_IMPORT_PREFIX}{e}")),
        Ok((done, via_server)) => {
            let text = format!(
                "imported {} from {}: {} requests (+{} ~{} -{}, {} kept)\n",
                done.collection,
                done.definition,
                done.requests,
                done.added,
                done.updated,
                done.removed,
                done.kept
            );
            let out = Out::data(cmd.json, json!(done), text);
            if via_server {
                out.note("http import: saved through the running server")
            } else {
                out
            }
        }
    }
}

/// The command `source` names: itself, or stdin (`stdin()`) for `-`;
/// trimmed. Not a curl command: a usage error.
fn curl_text(source: &str, stdin: impl FnOnce() -> std::io::Result<String>) -> Result<String, Out> {
    let text = if source == "-" {
        stdin().map_err(|e| Out::failure(format!("http import: stdin: {e}")))?
    } else {
        source.to_string()
    };
    let text = text.trim().to_string();
    if !is_curl_command(&text) {
        return Err(usage(
            "import",
            Usage("--curl: the command starts with `curl`".into()),
        ));
    }
    Ok(text)
}

/// `kludge http import --curl ...`: parse (a usage error answers before
/// stdin or the store), then preview or save - through the running
/// server when there is one, else into the store here.
fn import_curl_cli(args: &[String]) -> i32 {
    let cmd = match parse_curl_import(args) {
        Ok(c) => c,
        Err(u) => return usage("import", u).emit(),
    };
    let text = match curl_text(&cmd.source, || std::io::read_to_string(std::io::stdin())) {
        Ok(t) => t,
        Err(out) => return out.emit(),
    };
    curl_import_out(&cmd, &text, run_curl).emit()
}

/// The store read-only (the match's decision, `--dry-run`) and its
/// `[profiles] active`; `None` with no store yet (nothing to match).
fn curl_store_ro() -> Option<(Arc<dyn KvStore>, String)> {
    let db = kludge_storage::default_db_path();
    if !db.is_file() {
        return None;
    }
    let store = Arc::new(kludge_storage::SqliteStore::open_read_only(&db).ok()?);
    let snap = crate::config_hub::load_snapshot(
        &kludge_storage::ConfigStore::new(store.clone()),
        &crate::config_hub::Overrides::from_env(),
    );
    let profile = snap.config.profiles.starting_profile().to_string();
    Some((store, profile))
}

/// `opts` with the profile filled in (`--profile`, else `default`).
fn with_profile(opts: &CurlImportOpts, default: &str) -> CurlImportOpts {
    let mut o = opts.clone();
    if o.profile.is_none() {
        o.profile = Some(default.to_string());
    }
    o
}

/// A curl import: decided over the store read-only (`dry_run`: nothing
/// more), then saved - through the running server (it writes before it
/// replies; the decision here makes the exit code the contract's), else
/// into the store here after the server's first-start work. The flag
/// says whether the server saved it.
fn run_curl(
    text: &str,
    opts: &CurlImportOpts,
    dry_run: bool,
) -> Result<(CurlDone, bool), CurlError> {
    let plan = match curl_store_ro() {
        Some((kv, profile)) => import_curl_matched(&kv, text, &with_profile(opts, &profile), true)?,
        None => {
            // No store: nothing to match; the command still parses.
            kludge_tab_http::import::curl_request(text).map_err(CurlError::Request)?;
            if opts.entry.is_some() {
                return Err(CurlError::Failed(format!(
                    "the curl matches no request of {}",
                    opts.collection.as_deref().unwrap_or("curl")
                )));
            }
            CurlDone::WouldAddRequest {
                collection: opts.collection.clone().unwrap_or_else(|| "curl".into()),
                created_collection: true,
                near: None,
            }
        }
    };
    if dry_run {
        return Ok((plan, false));
    }
    if let CurlDone::Entry(e) = &plan
        && e.entry.is_none()
    {
        return Err(CurlError::Usage(format!(
            "the curl matches {} but captures nothing - name it with --entry",
            e.matched
        )));
    }
    if crate::server::server_running() {
        let is_entry = matches!(plan, CurlDone::Entry(_));
        let done = crate::client::http_curl_import(kludge_ipc::CurlImport {
            text: text.to_string(),
            collection: opts.collection.clone(),
            folder: opts.folder.clone(),
            name: opts.name.clone(),
            replace: opts.replace,
            entry: opts.entry.clone(),
            profile: opts.profile.clone(),
        })
        .map_err(|e| {
            if is_entry {
                CurlError::Failed(e.to_string())
            } else {
                CurlError::Request(e.to_string())
            }
        })?;
        // The plan's `near` (the server's reply carries none).
        let mut done = from_wire(done);
        if let (CurlDone::Request(d), CurlDone::WouldAddRequest { near, .. }) = (&mut done, plan) {
            d.near = near;
        }
        return Ok((done, true));
    }
    let cli = crate::config_cmd::open_store().map_err(|e| CurlError::Request(e.to_string()))?;
    let kv: Arc<dyn KvStore> = cli.kv.clone();
    for line in EnvStore::new(kv.clone()).prepare() {
        eprintln!("kludge: {line}");
    }
    let profile = crate::config_hub::load_snapshot(
        &cli.store,
        &crate::config_hub::Overrides::from_env(),
    )
    .config
    .profiles
    .starting_profile()
    .to_string();
    import_curl_matched(&kv, text, &with_profile(opts, &profile), false).map(|d| (d, false))
}

/// The server's reply as the CLI prints it.
fn from_wire(d: kludge_ipc::CurlImported) -> CurlDone {
    if d.kind == "entry" {
        return CurlDone::Entry(kludge_tab_http::import::EntryImported {
            collection: d.collection,
            matched: d.matched.unwrap_or(d.path),
            entry: d.entry,
            vars: d.vars,
            headers: d.headers,
            dropped: d.dropped,
            body: d.body,
            created: !d.updated,
            updated: d.updated,
        });
    }
    CurlDone::Request(CurlImported {
        collection: d.collection,
        folder: d.folder,
        name: d.name,
        path: d.path,
        created_collection: d.created_collection,
        replaced: d.replaced,
        dropped: d.dropped,
        near: None,
    })
}

/// An entry's `--json` (`kind` `entry`; a secret var's value masked).
fn entry_json(e: &kludge_tab_http::import::EntryImported) -> serde_json::Value {
    let vars: serde_json::Map<String, serde_json::Value> = e
        .vars
        .iter()
        .map(|(k, v)| {
            let v = if kludge_storage::is_secret_key(k) && !v.is_empty() {
                kludge_storage::MASK.to_string()
            } else {
                v.clone()
            };
            (k.clone(), json!(v))
        })
        .collect();
    json!({
        "kind": "entry",
        "collection": e.collection,
        "matched": e.matched,
        "entry": e.entry,
        "vars": vars,
        "headers": e.headers,
        "dropped": e.dropped,
        "created": e.created,
        "updated": e.updated,
        "near": null,
    })
}

/// What `import --curl` prints: an entry (`added entry <n> to <c>
/// (...)`), the dry run's preview of a request (nothing saved), or the
/// request `run` saved (`path` on stdout). `--json`: `{kind, collection,
/// matched, entry, vars, headers, dropped, created, updated}`, a request
/// adding `folder, name, path, created_collection` (a dry run's request:
/// the preview's fields too). A refusal is exit 1, a usage error exit 2,
/// one stderr line each.
fn curl_import_out(
    cmd: &CurlCmd,
    text: &str,
    run: impl FnOnce(&str, &CurlImportOpts, bool) -> Result<(CurlDone, bool), CurlError>,
) -> Out {
    let done = match run(text, &cmd.opts, cmd.dry_run) {
        Ok(d) => d,
        Err(CurlError::Usage(m)) => {
            return Out {
                notes: vec![format!("kludge: http import: {m}")],
                usage: true,
                ..Out::default()
            };
        }
        Err(CurlError::Failed(m)) => return Out::failure(format!("kludge: http import: {m}")),
        Err(CurlError::Request(m)) => return Out::failure(format!("http import: {m}")),
    };
    let (done, via_server) = done;
    let via = if via_server {
        " (through the running server)"
    } else {
        ""
    };
    match done {
        CurlDone::Entry(e) => {
            let name = e.entry.clone();
            let verb = if cmd.dry_run {
                "would add"
            } else if e.updated {
                "replaced"
            } else {
                "added"
            };
            let line = match &name {
                Some(n) => format!("{verb} entry {n} to {} {}\n", e.collection, e.detail()),
                None => format!(
                    "{verb} an entry to {} {} - name it with --entry\n",
                    e.collection,
                    e.detail()
                ),
            };
            let mut out = Out::data(cmd.json, entry_json(&e), line);
            if !e.dropped.is_empty() {
                out = out.note(format!(
                    "http import: left out {} (credentials and the request's own headers)",
                    e.dropped.join(", ")
                ));
            }
            if cmd.dry_run {
                out = out.note("http import: dry run, nothing saved");
            } else if via_server {
                out = out.note("http import: saved through the running server");
            }
            out
        }
        CurlDone::WouldAddRequest {
            collection,
            created_collection,
            near,
        } => match kludge_tab_http::import::preview_curl(text, cmd.opts.name.as_deref()) {
            Err(e) => Out::failure(format!("http import: {e}")),
            Ok(p) => {
                let note = if p.masked() {
                    "http import: dry run, nothing saved; secret values masked"
                } else {
                    "http import: dry run, nothing saved"
                };
                let folder = cmd.opts.folder.clone();
                let path = match &folder {
                    Some(f) => format!("{collection}/{f}/{}", p.name),
                    None => format!("{collection}/{}", p.name),
                };
                let mut value = json!(p);
                for (k, v) in [
                    ("kind", json!("request")),
                    ("collection", json!(collection)),
                    ("matched", serde_json::Value::Null),
                    ("entry", serde_json::Value::Null),
                    ("vars", json!({})),
                    ("created", json!(false)),
                    ("updated", json!(false)),
                    ("folder", json!(folder)),
                    ("path", json!(path)),
                    ("created_collection", json!(created_collection)),
                    ("near", json!(near)),
                ] {
                    value[k] = v;
                }
                let mut out = Out::data(cmd.json, value, preview_text(&p));
                if let Some(n) = left_out_note(&p.dropped) {
                    out = out.note(n);
                }
                if let Some(n) = near_note(near.as_ref()) {
                    out = out.note(n);
                }
                out.note(note)
            }
        },
        CurlDone::Request(d) => {
            let value = json!({
                "kind": "request",
                "collection": d.collection,
                "matched": null,
                "entry": null,
                "vars": {},
                "headers": [],
                "dropped": d.dropped,
                "created": !d.replaced,
                "updated": d.replaced,
                "folder": d.folder,
                "name": d.name,
                "path": d.path,
                "created_collection": d.created_collection,
                "near": d.near,
            });
            let place = match &d.folder {
                Some(f) => format!("{}/{f}", d.collection),
                None => d.collection.clone(),
            };
            let note = format!(
                "http import: {} `{}` in {place}{}{}",
                if d.replaced { "replaced" } else { "added" },
                d.name,
                if d.created_collection {
                    " (new collection)"
                } else {
                    ""
                },
                via,
            );
            let mut out = Out::data(cmd.json, value, format!("{}\n", d.path));
            if let Some(n) = left_out_note(&d.dropped) {
                out = out.note(n);
            }
            if let Some(n) = near_note(d.near.as_ref()) {
                out = out.note(n);
            }
            out.note(note)
        }
    }
}

/// `http import: not an entry - nearest <path>: <why>` when the curl
/// matched no request but one came close (8.5).
fn near_note(near: Option<&kludge_tab_http::import::Near>) -> Option<String> {
    near.map(|n| format!("http import: not an entry - nearest {}: {}", n.path, n.why))
}

/// `http import: left out Authorization (your presets and profiles
/// supply credentials)` when a request import left a credential out.
fn left_out_note(dropped: &[String]) -> Option<String> {
    (!dropped.is_empty()).then(|| {
        format!(
            "http import: left out {} (your presets and profiles supply credentials)",
            dropped.join(", ")
        )
    })
}

/// A dry run's text: the request line, then `name` / `auth` / `query` /
/// `header` / `body` rows (values as masked).
fn preview_text(p: &kludge_tab_http::import::CurlPreview) -> String {
    let mut rows = vec![
        vec!["name".to_string(), p.name.clone()],
        vec!["auth".into(), p.auth.unwrap_or("-").to_string()],
    ];
    for q in &p.query {
        rows.push(vec!["query".into(), format!("{}={}", q.key, q.value)]);
    }
    for h in &p.headers {
        rows.push(vec!["header".into(), format!("{}: {}", h.key, h.value)]);
    }
    let body = if p.body.preview.is_empty() {
        p.body.kind.to_string()
    } else {
        format!("{}  {}", p.body.kind, p.body.preview)
    };
    rows.push(vec!["body".into(), body]);
    format!("{} {}\n{}", p.method, p.url, table(&rows))
}

/// Import `path` through the running server, else into the store here.
fn import(path: &std::path::Path, link: bool) -> color_eyre::Result<()> {
    let (summary, lines, via) = if crate::server::server_running() {
        let (s, l) = crate::client::http_import(path, link)?;
        (s, l, " (through the running server)")
    } else {
        let cli = crate::config_cmd::open_store()?;
        let kv: Arc<dyn KvStore> = cli.kv.clone();
        for line in EnvStore::new(kv.clone()).prepare() {
            eprintln!("kludge: {line}");
        }
        let rep = kludge_tab_http::import::import_into_store(&kv, path, link)
            .map_err(|e| eyre!("http import: {e}"))?;
        (rep.summary(), rep.lines, "")
    };
    eprintln!("{summary}{via}");
    for l in lines {
        eprintln!("  {l}");
    }
    Ok(())
}

/// `<path> [--link]`, the path made absolute against this process's cwd
/// (the server's is not the user's).
fn parse_import(args: &[String]) -> color_eyre::Result<(PathBuf, bool)> {
    let mut path = None;
    let mut link = false;
    for a in args {
        match a.as_str() {
            "--link" => link = true,
            s if s.starts_with('-') => return Err(eyre!("http import: unknown flag `{s}`")),
            s if path.is_none() => path = Some(PathBuf::from(s)),
            s => return Err(eyre!("http import: one path only (also got `{s}`)")),
        }
    }
    let path = path.ok_or_else(|| eyre!("http import: needs a path"))?;
    let path = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()?.join(path)
    };
    if !path.exists() {
        return Err(eyre!("http import: {} does not exist", path.display()));
    }
    Ok((path, link))
}

fn print_help() {
    eprintln!("{}", help_text());
}

/// `kludge http --help`: import and run, then the quick-access verbs.
fn help_text() -> String {
    let mut verbs = String::from(
        "\n\nQUICK ACCESS (`kl http <verb>`; `kl http` alone opens the tab). A <path> is\n\
         collection/folder/name; --profile (or --env) picks the profile, default the\n\
         [profiles] active one; data goes to stdout, messages to stderr; --json on\n\
         every verb; exit 0 ok, 1 failed (not found, a check, --fail), 2 usage:",
    );
    let usages = VERBS.iter().map(|(_, u)| *u);
    for u in usages.chain([crate::tab_open::OPEN_USAGE]) {
        for line in u.lines() {
            let indent = if line.starts_with("kludge http") {
                "  "
            } else {
                "      "
            };
            verbs.push('\n');
            verbs.push_str(indent);
            verbs.push_str(line);
        }
    }
    format!(
        "{}{verbs}",
        "kludge http - the HTTP tab's collections from the command line\n\
         \n\
         USAGE:\n  \
             kludge http import <path> [--link]\n  \
             kludge http import --curl '<curl command>'|- [--collection <name>]\n      \
                 [--folder <a/b>] [--name <request name>] [--replace] [--dry-run] [--json]\n      \
                 Import a collection: a Bruno folder (with bruno.json; its\n      \
                 environments/*.bru go into the same-named profiles' [http] part,\n      \
                 existing keys kept), a Postman v2.1 export (.json), an OpenAPI 3\n      \
                 file (YAML or JSON), an Insomnia v4 export or a HAR 1.2 file.\n      \
                 --link keeps a Bruno folder linked: R in the HTTP sidebar\n      \
                 re-reads it ([http] watch_linked = true watches it).\n      \
                 --curl adds one request (the command, or - for stdin), by default\n      \
                 to the `curl` collection; a file holding a curl command works too.\n      \
                 `kludge http import --help` lists its flags.\n  \
             kludge http run <collection[/folder]> [--data rows.csv|rows.json]\n      \
                 [--env <profile>] [--report out.xml|out.json] [--iterations n]\n      \
                 [--delay ms] [--bail]\n      \
                 Run every request in it, in tree order, as the tab's runner does\n      \
                 (scripts, checks; a data file's rows as {{column}} vars, one per\n      \
                 iteration). Prints a line per step, writes the report (JUnit XML,\n      \
                 or JSON for .json) and exits 1 when a step failed. Read-only.\n\
         \n\
         With a server running, the import saves through it and every session's\n\
         HTTP tab re-reads its collections."
    )
}

#[cfg(test)]
mod edit_tests;

#[cfg(test)]
mod entries_tests;

#[cfg(test)]
mod flows_tests;

#[cfg(test)]
mod url_tests;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn import_args_parse() {
        let dir = std::env::temp_dir();
        let d = dir.to_string_lossy().into_owned();
        let (p, link) = parse_import(&[d.clone(), "--link".into()]).unwrap();
        assert_eq!((p, link), (dir.clone(), true));
        let (_, link) = parse_import(std::slice::from_ref(&d)).unwrap();
        assert!(!link);
        assert!(parse_import(&[]).is_err());
        assert!(parse_import(&[d.clone(), "--bad".into()]).is_err());
        assert!(parse_import(&[d.clone(), d]).is_err());
        assert!(parse_import(&["/no/such/kludge/path".into()]).is_err());
    }

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn run_args_parse() {
        let (o, report) = parse_run(&args(&[
            "api/users",
            "--data",
            "rows.csv",
            "--env",
            "qa",
            "--report",
            "out.xml",
            "--iterations",
            "3",
            "--delay",
            "50",
            "--bail",
        ]))
        .unwrap();
        assert_eq!(o.target, "api/users");
        assert_eq!(o.data.as_deref(), Some(std::path::Path::new("rows.csv")));
        assert_eq!(
            (o.profile.as_str(), o.iterations, o.delay_ms, o.bail),
            ("qa", 3, 50, true)
        );
        assert!(report.unwrap().ends_with("out.xml"));
        let (o, report) = parse_run(&args(&["api"])).unwrap();
        assert_eq!((o.iterations, o.bail, report), (1, false, None));
        assert!(parse_run(&args(&[])).is_err());
        assert!(parse_run(&args(&["a", "b"])).is_err());
        assert!(parse_run(&args(&["a", "--iterations", "0"])).is_err());
        assert!(parse_run(&args(&["a", "--delay"])).is_err());
        assert!(parse_run(&args(&["a", "--nope"])).is_err());
    }

    /// The exit code: 0 when every step passed, 1 when one failed; the
    /// report file written. A loopback server, a store in a temp dir.
    #[test]
    fn run_exit_code_and_report() {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut s) = conn else { break };
                let mut line = String::new();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let _ = r.read_line(&mut line);
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                        break;
                    }
                }
                let code = if line.contains("/bad") { 500 } else { 200 };
                let _ = write!(
                    s,
                    "HTTP/1.1 {code} X\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok"
                );
            }
        });
        let rt = crate::app::test_support::runtime();
        let dir = std::env::temp_dir().join(format!("kludge-http-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap();
        let kv: Arc<dyn KvStore> = Arc::new(db);
        EnvStore::new(kv.clone()).seed_defaults().unwrap();
        let req = |name: &str, path: &str| kludge_tab_http::SavedRequest {
            name: name.into(),
            method: "GET".into(),
            url: format!("http://127.0.0.1:{port}{path}"),
            timeout_ms: 10_000,
            follow_redirects: true,
            max_redirects: 10,
            folder: if path == "/bad" {
                "broken".into()
            } else {
                String::new()
            },
            ..kludge_tab_http::SavedRequest::default()
        };
        let mut c = kludge_tab_http::Collection {
            name: "smoke".into(),
            requests: vec![req("ok", "/ok"), req("bad", "/bad")],
            ..kludge_tab_http::Collection::default()
        };
        c.normalize();
        kv.put(
            "http/collections",
            b"smoke",
            &serde_json::to_vec(&c).unwrap(),
        )
        .unwrap();
        let mut opts = kludge_tab_http::HeadlessRun {
            target: "smoke".into(),
            iterations: 1,
            cwd: dir.clone(),
            ..kludge_tab_http::HeadlessRun::default()
        };
        let report = dir.join("out.xml");
        assert_eq!(
            execute_run(kv.clone(), rt.clone(), &opts, Some(&report)).unwrap(),
            1
        );
        let xml = std::fs::read_to_string(&report).unwrap();
        assert!(xml.contains("tests=\"2\" failures=\"1\""), "{xml}");
        opts.target = "smoke/broken".into();
        assert_eq!(execute_run(kv.clone(), rt.clone(), &opts, None).unwrap(), 1);
        // Only the passing request: 0.
        let mut c2 = c.clone();
        c2.name = "green".into();
        c2.requests.retain(|r| r.name == "ok");
        kv.put(
            "http/collections",
            b"green",
            &serde_json::to_vec(&c2).unwrap(),
        )
        .unwrap();
        opts.target = "green".into();
        let json = dir.join("out.json");
        assert_eq!(
            execute_run(kv.clone(), rt.clone(), &opts, Some(&json)).unwrap(),
            0
        );
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&json).unwrap()).unwrap();
        assert_eq!(v["passed"], 1);
        opts.target = "nope".into();
        assert!(execute_run(kv, rt, &opts, None).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What the fixture's server saw.
    #[derive(Default)]
    pub(crate) struct Seen {
        /// Requests to `/token`.
        pub token_calls: std::sync::atomic::AtomicUsize,
        /// `(path, body)` of every other request.
        pub requests: std::sync::Mutex<Vec<(String, String)>>,
        /// Every other request whole (method, headers), in order.
        pub wire: std::sync::Mutex<Vec<Wire>>,
    }

    /// One request as the fixture's server read it.
    #[derive(Clone, Debug, Default)]
    pub(crate) struct Wire {
        pub method: String,
        pub path: String,
        pub headers: Vec<(String, String)>,
        pub body: String,
    }

    impl Wire {
        /// Header `name`'s value (any case), the first.
        pub(crate) fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.as_str())
        }
    }

    /// One HTTP/1.1 exchange on `s`: `/token` answers a token (counted),
    /// `/fail` a 500, anything else 200 with a JSON body and `x-test: yes`.
    fn answer(mut s: std::net::TcpStream, seen: &Seen) {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::sync::atomic::Ordering;
        let mut r = BufReader::new(s.try_clone().unwrap());
        let mut line = String::new();
        let _ = r.read_line(&mut line);
        let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
        let method = line.split_whitespace().next().unwrap_or("").to_string();
        let mut len = 0usize;
        let mut headers = Vec::new();
        loop {
            let mut h = String::new();
            if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                break;
            }
            if let Some((k, v)) = h.split_once(':') {
                headers.push((k.trim().to_string(), v.trim().to_string()));
                if k.eq_ignore_ascii_case("content-length") {
                    len = v.trim().parse().unwrap_or(0);
                }
            }
        }
        let mut body = vec![0u8; len];
        let _ = r.read_exact(&mut body);
        let (code, text) = if path.starts_with("/token") {
            let n = seen.token_calls.fetch_add(1, Ordering::SeqCst) + 1;
            (
                200,
                format!(r#"{{"access_token":"tok-{n}-zz","expires_in":3600}}"#),
            )
        } else {
            let text = String::from_utf8_lossy(&body).into_owned();
            seen.wire.lock().unwrap().push(Wire {
                method,
                path: path.clone(),
                headers,
                body: text.clone(),
            });
            seen.requests.lock().unwrap().push((path.clone(), text));
            if path.starts_with("/fail") {
                (500, r#"{"error":"boom"}"#.to_string())
            } else {
                (200, r#"{"users":["zebra-crossing"],"n":1}"#.to_string())
            }
        };
        let _ = write!(
            s,
            "HTTP/1.1 {code} X\r\ncontent-type: application/json\r\nx-test: yes\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
            text.len()
        );
    }

    /// A store in a temp dir with profile `dev` (`BASE` = a loopback
    /// server the fixture owns, a secret `API_KEY`, the `JWT` token preset
    /// against that server), collection `api` (`users/list`, `users/get`,
    /// `admin/purge` - a 500 behind the preset -, `ping`) and `providers`
    /// (`runprovider`), and a Valkey reader over the Cloud tab's Adapt
    /// mocks (`adaptv2:dev:provider-000`.. and `adaptv2:dev:not-a-provider`).
    pub(crate) struct Fixture {
        pub dir: PathBuf,
        pub kv: Arc<dyn KvStore>,
        pub seen: Arc<Seen>,
        pub providers: kludge_config::ProvidersConfig,
        valkey: Option<Arc<dyn ValkeyReader>>,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Fixture {
        pub(crate) fn new() -> Self {
            use kludge_storage::Section;
            static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let dir =
                std::env::temp_dir().join(format!("kludge-http-verbs-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let seen = Arc::new(Seen::default());
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
            let s2 = seen.clone();
            std::thread::spawn(move || {
                for conn in listener.incoming() {
                    let Ok(c) = conn else { break };
                    answer(c, &s2);
                }
            });
            let kv: Arc<dyn KvStore> =
                Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap());
            let envs = EnvStore::new(kv.clone());
            envs.seed_defaults().unwrap();
            let mut dev = envs.load("dev").unwrap().unwrap();
            for (k, v) in [
                ("BASE", base.as_str()),
                ("API_KEY", "k-very-secret-1"),
                ("JWT_OAUTH_URL", &format!("{base}/token")),
                ("JWT_OAUTH_CLIENT_ID", "client-1"),
                ("JWT_OAUTH_CLIENT_SECRET", "cs-hidden-1"),
            ] {
                dev.set(Section::Http, k, v);
            }
            envs.save(&dev).unwrap();
            let req = |folder: &str, name: &str, method: &str, path: &str| {
                kludge_tab_http::SavedRequest {
                    name: name.into(),
                    method: method.into(),
                    url: format!("{{{{BASE}}}}{path}"),
                    folder: folder.into(),
                    timeout_ms: 10_000,
                    follow_redirects: true,
                    max_redirects: 10,
                    ..kludge_tab_http::SavedRequest::default()
                }
            };
            let mut get = req("users", "get", "GET", "/users/1");
            get.headers.push(kludge_tab_http::KvPair {
                key: "X-Api-Key".into(),
                value: "{{API_KEY}}".into(),
                enabled: true,
                secret: false,
            });
            let mut purge = req("admin", "purge", "DELETE", "/fail");
            purge.auth.preset = "JWT".into();
            let mut api = kludge_tab_http::Collection {
                name: "api".into(),
                folders: vec!["users".into(), "admin".into()],
                requests: vec![
                    req("", "ping", "GET", "/ping"),
                    req("users", "list", "GET", "/users?api_key={{API_KEY}}"),
                    get,
                    purge,
                ],
                ..kludge_tab_http::Collection::default()
            };
            let mut run = req("", "runprovider", "POST", "/runprovider");
            run.body_kind = kludge_tab_http::BodyKind::Json;
            let mut providers = kludge_tab_http::Collection {
                name: "providers".into(),
                requests: vec![run],
                ..kludge_tab_http::Collection::default()
            };
            for c in [&mut api, &mut providers] {
                c.normalize();
                kv.put(
                    "http/collections",
                    c.name.as_bytes(),
                    &serde_json::to_vec(c).unwrap(),
                )
                .unwrap();
            }
            let providers = kludge_config::ProvidersConfig {
                valkey: "redis://mock.local:6379".into(),
                prefix: "adaptv2:dev:".into(),
                security_context: "ctx-123".into(),
                ..kludge_config::ProvidersConfig::default()
            };
            let valkey = Self::valkey(&kv);
            Self {
                dir,
                kv,
                seen,
                providers,
                valkey,
            }
        }

        #[cfg(feature = "tab-cloud")]
        fn valkey(kv: &Arc<dyn KvStore>) -> Option<Arc<dyn ValkeyReader>> {
            let mocks = kludge_tab_cloud::mock::adapt_mocks(4, 0);
            let hub = kludge_tab_cloud::hub::CloudHub::with_parts(
                Arc::new(kludge_tab_cloud::auth::CredCache::new()),
                mocks.backends(),
            );
            Some(Arc::new(crate::valkey_reader::CloudValkeyReader::new(
                hub,
                kv.clone(),
                crate::app::test_support::runtime(),
                kludge_tab_api::SessionCtx::default(),
            )))
        }

        #[cfg(not(feature = "tab-cloud"))]
        fn valkey(_kv: &Arc<dyn KvStore>) -> Option<Arc<dyn ValkeyReader>> {
            None
        }

        /// The verbs' environment over this store (profile `dev`, piped).
        pub(crate) fn env(&self) -> CliEnv {
            CliEnv {
                kv: self.kv.clone(),
                rt: crate::app::test_support::runtime(),
                cwd: self.dir.clone(),
                providers: self.providers.clone(),
                history_body_kb: 256,
                default_profile: "dev".into(),
                valkey: self.valkey.clone(),
                tty: false,
                server: false,
                backup: |_| Err("no store backup in this test".into()),
            }
        }
    }

    fn verb(env: &CliEnv, line: &[&str]) -> Out {
        run_verb(env, &args(line))
    }

    #[test]
    fn history_takes_its_query_on_stdin() {
        let p = |v: &str, a: &[&str]| parse_verb(v, &args(a));
        assert_eq!(
            p("history", &["-", "-n", "3"]).unwrap().verb,
            Verb::History {
                n: 3,
                query: "-".into(),
                reveal: false,
            }
        );
        let mut q = "-".to_string();
        crate::stdin_query::resolve(
            &mut q,
            &mut crate::stdin_query::tests::Piped::new("Bearer abc123\n"),
        )
        .unwrap();
        assert_eq!(q, "Bearer abc123");
        assert_eq!(
            p("history", &["zebra", "-"]).unwrap_err().0,
            crate::stdin_query::DASH_NOT_ALONE
        );
    }

    #[test]
    fn the_verbs_parse() {
        let p = |v: &str, a: &[&str]| parse_verb(v, &args(a));
        let c = p(
            "send",
            &["api/x", "-i", "--fail", "--var", "A=1", "--env", "qa"],
        )
        .unwrap();
        assert_eq!(
            c.verb,
            Verb::Send {
                path: "api/x".into(),
                include: true,
                fail: true,
                provider: None,
                edit: Edit::No,
            }
        );
        assert_eq!(c.vars, [("A".to_string(), "1".to_string())]);
        assert_eq!(c.profile.as_deref(), Some("qa"));
        assert!(!c.needs_valkey());
        assert!(p("send", &["a", "--provider", "x"]).unwrap().needs_valkey());
        assert_eq!(
            p("history", &["-n", "3", "zebra", "crossing"])
                .unwrap()
                .verb,
            Verb::History {
                n: 3,
                query: "zebra crossing".into(),
                reveal: false,
            }
        );
        assert_eq!(
            p("history", &["show", "17"]).unwrap().verb,
            Verb::HistoryShow {
                id: 17,
                reveal: false
            }
        );
        assert_eq!(
            p("history", &["show", "17", "--reveal"]).unwrap().verb,
            Verb::HistoryShow {
                id: 17,
                reveal: true
            }
        );
        assert_eq!(
            p("history", &["--reveal", "-n", "2"]).unwrap().verb,
            Verb::History {
                n: 2,
                query: String::new(),
                reveal: true,
            }
        );
        assert!(p("history", &["show", "x"]).is_err());
        assert!(p("send", &["a", "--var", "nokey"]).is_err());
        assert_eq!(
            p("code", &["a", "--lang", "PY"]).unwrap().verb,
            Verb::Code {
                path: "a".into(),
                lang: CodeLang::Py
            }
        );
        assert!(p("code", &["a"]).is_err());
        assert_eq!(
            p("providers", &["show", "x"]).unwrap().verb,
            Verb::ProviderShow { name: "x".into() }
        );
        assert!(p("ls", &["--reveal"]).is_err());
        assert_eq!(
            p(
                "hurl",
                &["api", "--run", "-o", "a.hurl", "--", "--verbose", "--json"]
            )
            .unwrap()
            .verb,
            Verb::Hurl {
                target: "api".into(),
                out: Some("a.hurl".into()),
                run: true,
                hurl_args: vec!["--verbose".into(), "--json".into()]
            }
        );
        assert_eq!(
            p("hurl", &["api", "--", "-v"]).unwrap_err(),
            Usage("hurl's own arguments (after --) need --run".into())
        );
        assert!(p("hurl", &[]).is_err());
        // The help names every verb.
        let help = help_text();
        for (v, _) in VERBS {
            assert!(help.contains(&format!("kludge http {v}")), "{v}");
        }
    }

    /// Every `import --curl` flag parses (`=` forms too); a bad one is a
    /// usage error naming it, exit 2 with the import usage, nothing on
    /// stdout.
    #[test]
    fn import_curl_flags_parse() {
        let p = |a: &[&str]| parse_curl_import(&args(a));
        let c = p(&[
            "--curl",
            "curl https://h.test/x",
            "--collection",
            " shop ",
            "--folder=/a/b/",
            "--name",
            "list",
            "--replace",
            "--dry-run",
            "--json",
        ])
        .unwrap();
        assert_eq!(
            c,
            CurlCmd {
                source: "curl https://h.test/x".into(),
                opts: CurlImportOpts {
                    collection: Some("shop".into()),
                    folder: Some("a/b".into()),
                    name: Some("list".into()),
                    replace: true,
                    entry: None,
                    profile: None,
                },
                dry_run: true,
                json: true,
            }
        );
        let c = p(&["--curl", "-"]).unwrap();
        assert_eq!(c.source, "-");
        assert_eq!(c.opts, CurlImportOpts::default());
        assert!(!c.dry_run && !c.json);
        for (bad, why) in [
            (&["--curl"][..], "--curl needs a value"),
            (&["--json"][..], "needs --curl"),
            (&["--curl", "wget x"][..], "starts with `curl`"),
            (&["--curl", "curl h", "--collection", "a/b"][..], "has no /"),
            (
                &["--curl", "curl h", "--collection", ""][..],
                "--collection",
            ),
            (
                &["--curl", "curl h", "--folder", "a//b"][..],
                "empty folder",
            ),
            (&["--curl", "curl h", "--name", " "][..], "--name"),
            (&["--curl", "curl h", "--link"][..], "--link"),
            (
                &["--curl", "curl h", "--bogus"][..],
                "unknown flag `--bogus`",
            ),
            (&["--curl", "curl h", "/some/path"][..], "unexpected"),
        ] {
            let e = p(bad).unwrap_err();
            assert!(e.0.contains(why), "{bad:?}: {e}");
        }
        // Through `run_verb`: exit 2, the import usage on stderr.
        let fx = Fixture::new();
        let env = fx.env();
        let out = verb(&env, &["import", "--curl", "curl h", "--folder", "a//b"]);
        assert_eq!(out.code(), 2);
        assert!(out.stdout.is_empty());
        let err = out.notes.join("\n");
        assert!(err.contains("kludge http import --curl <cmd|->"), "{err}");
        // `-` with a stdin that is no curl command: usage too.
        let bad = curl_text("-", || Ok("wget x\n".into())).unwrap_err();
        assert_eq!(bad.code(), 2);
        assert_eq!(
            curl_text("-", || Ok("  curl https://h.test/\n".into())).unwrap(),
            "curl https://h.test/"
        );
    }

    /// The collection rows as stored, for "nothing was written".
    fn collection_rows(kv: &Arc<dyn KvStore>) -> Vec<(Vec<u8>, Vec<u8>)> {
        kv.iter("http/collections", 0, usize::MAX).unwrap()
    }

    /// `--collection` / `--folder` / `--name` into a new collection and a
    /// nested folder: `created_collection` true, then false for a second
    /// request into it; the JSON shape is exactly the five fields.
    #[test]
    fn import_curl_into_a_new_collection_and_folder() {
        let fx = Fixture::new();
        let env = fx.env();
        let out = verb(
            &env,
            &[
                "import",
                "--curl",
                "curl -X POST https://h.test/v1/items -d '{\"a\":1}'",
                "--collection",
                "shop",
                "--folder",
                "orders/new",
                "--name",
                "create item",
                "--json",
            ],
        );
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(
            v,
            json!({
                "kind": "request",
                "collection": "shop",
                "matched": null,
                "entry": null,
                "vars": {},
                "headers": [],
                "dropped": [],
                "created": true,
                "updated": false,
                "folder": "orders/new",
                "name": "create item",
                "path": "shop/orders/new/create item",
                "created_collection": true,
                "near": null,
            })
        );
        assert_eq!(
            out.notes,
            ["http import: added `create item` in shop/orders/new (new collection)"]
        );
        // A second one, default name, into the same folder.
        let out = verb(
            &env,
            &[
                "import",
                "--curl",
                "curl https://h.test/v1/items",
                "--collection",
                "shop",
                "--folder",
                "orders/new",
                "--json",
            ],
        );
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert_eq!(out.value["created_collection"], false);
        assert_eq!(out.value["name"], "GET /v1/items");
        // Plain: the path on stdout.
        let out = verb(&env, &["import", "--curl", "curl https://h.test/ping"]);
        assert_eq!(out.stdout, "curl/GET /ping\n");
        let c = collection_rows(&fx.kv);
        let shop: kludge_tab_http::Collection =
            serde_json::from_slice(&c.iter().find(|(k, _)| k == b"shop").unwrap().1).unwrap();
        assert_eq!(shop.folders, ["orders", "orders/new"]);
        assert_eq!(shop.requests.len(), 2);
    }

    /// A `--name` already used in that folder: exit 1, one stderr line
    /// naming it and `--replace`, nothing written. `--replace` overwrites
    /// it in place: still one request, the new URL.
    #[test]
    fn a_taken_name_exits_1_and_replace_overwrites() {
        let fx = Fixture::new();
        let env = fx.env();
        let base = [
            "import",
            "--collection",
            "api",
            "--folder",
            "users",
            "--name",
            "list",
        ];
        let with = |cmd: &str, extra: &[&str]| {
            let mut a: Vec<&str> = base.to_vec();
            a.extend(["--curl", cmd]);
            a.extend(extra);
            verb(&env, &a)
        };
        let before = collection_rows(&fx.kv);
        let out = with("curl https://h.test/v2/users", &["--json"]);
        assert_eq!(out.code(), 1);
        assert!(out.stdout.is_empty());
        assert_eq!(
            out.notes,
            ["http import: request `list` already exists in api/users (--replace overwrites it)"]
        );
        assert_eq!(collection_rows(&fx.kv), before, "nothing written");
        let out = with("curl https://h.test/v2/users", &["--replace", "--json"]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert_eq!(out.value["path"], "api/users/list");
        assert_eq!(out.value["created_collection"], false);
        let rows = verb(&env, &["ls", "api/users", "--json"]);
        let lists: Vec<&serde_json::Value> = rows
            .value
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["name"] == "list")
            .collect();
        assert_eq!(lists.len(), 1);
        assert_eq!(lists[0]["url"], "https://h.test/v2/users");
        // In place: still the first request of the folder.
        assert_eq!(rows.value[0]["name"], "list");
    }

    /// `--dry-run --json` parses only: no row changes, and the
    /// `Authorization` header, `?api_key=` and a JSON body's `password`
    /// are masked; the `Authorization` header is left out (8.3.1).
    #[test]
    fn dry_run_writes_nothing_and_masks() {
        let fx = Fixture::new();
        let env = fx.env();
        let before = collection_rows(&fx.kv);
        let profiles = fx.kv.iter("env/profiles", 0, usize::MAX).unwrap();
        let cmd = "curl -X POST 'https://h.test/v1/login?api_key=k-SECRET-1&page=2' \
                   -H 'Authorization: Bearer tok-SECRET-2' -H 'Accept: application/json' \
                   -H 'Content-Type: application/json' \
                   -d '{\"user\":\"me\",\"password\":\"pw-SECRET-3\"}'";
        let out = verb(&env, &["import", "--curl", cmd, "--dry-run", "--json"]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert_eq!(collection_rows(&fx.kv), before, "nothing written");
        assert_eq!(fx.kv.iter("env/profiles", 0, usize::MAX).unwrap(), profiles);
        let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(
            v,
            json!({
                "method": "POST",
                "url": "https://h.test/v1/login",
                "name": "POST /v1/login",
                // 8.3.1: the credential is left out, named in `dropped`.
                "headers": [
                    {"key": "Accept", "value": "application/json", "masked": false},
                    {"key": "Content-Type", "value": "application/json", "masked": false},
                ],
                "query": [
                    {"key": "api_key", "value": "********", "masked": true},
                    {"key": "page", "value": "2", "masked": false},
                ],
                "body": {"kind": "json", "preview": "{\"password\":\"********\",\"user\":\"me\"}"},
                "auth": null,
                // 8.1: the decision's fields (no match: a request).
                "kind": "request",
                "collection": "curl",
                "matched": null,
                "entry": null,
                "vars": {},
                "dropped": ["Authorization"],
                "created": false,
                "updated": false,
                "folder": null,
                "path": "curl/POST /v1/login",
                "created_collection": true,
                "near": null,
            })
        );
        let all = format!("{}{}", out.stdout, out.notes.join("\n"));
        assert!(!all.contains("SECRET"), "{all}");
        // The text form masks the same.
        let out = verb(&env, &["import", "--curl", cmd, "--dry-run"]);
        assert!(
            out.stdout.starts_with("POST https://h.test/v1/login\n"),
            "{}",
            out.stdout
        );
        assert!(!out.stdout.contains("Authorization"), "{}", out.stdout);
        assert!(
            out.notes.iter().any(|n| n
                == "http import: left out Authorization (your presets and profiles supply credentials)"),
            "{:?}",
            out.notes
        );
        assert!(!out.stdout.contains("SECRET"), "{}", out.stdout);
        let dry = |cmd: &str| verb(&env, &["import", "--curl", cmd, "--dry-run", "--json"]).value;
        let v = dry("curl -u me:pw-SECRET https://h.test/");
        assert_eq!((&v["auth"], &v["dropped"]), (&serde_json::Value::Null, &json!(["Authorization"])));
        let v = dry("curl https://h.test/");
        assert_eq!((&v["auth"], &v["dropped"]), (&serde_json::Value::Null, &json!([])));
        assert_eq!(collection_rows(&fx.kv), before, "still nothing written");
    }

    /// A real import's `path` is the row `http ls` prints; `ls --json`
    /// has `collection` / `folder` / `name` for a root request, a
    /// foldered one and a name holding `/`.
    #[test]
    fn the_import_path_is_the_ls_row_and_ls_json_names_its_parts() {
        let fx = Fixture::new();
        let env = fx.env();
        let out = verb(
            &env,
            &[
                "import",
                "--curl",
                "curl -X POST https://h.test/v1/items",
                "--json",
            ],
        );
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        let path = out.value["path"].as_str().unwrap().to_string();
        assert_eq!(path, "curl/POST /v1/items");
        let ls = verb(&env, &["ls"]);
        assert!(
            ls.stdout
                .lines()
                .any(|l| l.split("  ").map(str::trim).any(|c| c == path)),
            "{}",
            ls.stdout
        );
        let rows = verb(&env, &["ls", "--json"]).value;
        let row = |p: &str| {
            rows.as_array()
                .unwrap()
                .iter()
                .find(|r| r["path"] == p)
                .unwrap_or_else(|| panic!("{p} in {rows}"))
                .clone()
        };
        let r = row(&path);
        assert_eq!(
            (&r["collection"], &r["folder"], &r["name"], &r["method"]),
            (
                &json!("curl"),
                &serde_json::Value::Null,
                &json!("POST /v1/items"),
                &json!("POST")
            )
        );
        let r = row("api/ping");
        assert_eq!(
            (&r["collection"], &r["folder"], &r["name"]),
            (&json!("api"), &serde_json::Value::Null, &json!("ping"))
        );
        let r = row("api/users/list");
        assert_eq!(
            (&r["collection"], &r["folder"], &r["name"]),
            (&json!("api"), &json!("users"), &json!("list"))
        );
    }

    /// `http ls` lists the two-folder fixture in tree order (folders in
    /// their order, then the root's requests); a folder narrows it.
    #[test]
    fn ls_lists_the_tree_in_order() {
        let fx = Fixture::new();
        let env = fx.env();
        let out = verb(&env, &["ls"]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        let paths: Vec<&str> = out
            .stdout
            .lines()
            .map(|l| l.split_whitespace().nth(1).unwrap())
            .collect();
        assert_eq!(
            paths,
            [
                "api/users/list",
                "api/users/get",
                "api/admin/purge",
                "api/ping",
                "providers/runprovider"
            ]
        );
        assert_eq!(
            out.stdout.lines().next().unwrap(),
            "GET     api/users/list         {{BASE}}/users?api_key={{API_KEY}}"
        );
        let out = verb(&env, &["ls", "api/admin", "--json"]);
        assert_eq!(out.value[0]["path"], "api/admin/purge");
        assert_eq!(out.value.as_array().unwrap().len(), 1);
        assert_eq!(verb(&env, &["ls", "nope"]).code(), 1);
    }

    /// `http show` resolves `{{KEY}}` from the chosen profile and masks a
    /// secret unless `--reveal`; another profile resolves differently.
    #[test]
    fn show_resolves_and_masks() {
        let fx = Fixture::new();
        let env = fx.env();
        let out = verb(&env, &["show", "api/users/get"]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert!(
            out.stdout.starts_with("GET http://127.0.0.1:"),
            "{}",
            out.stdout
        );
        assert!(
            out.stdout.contains("X-Api-Key: ********\n"),
            "{}",
            out.stdout
        );
        assert!(!out.stdout.contains("k-very-secret-1"));
        assert!(
            out.notes.iter().any(|n| n.contains("masked")),
            "{:?}",
            out.notes
        );
        let out = verb(&env, &["show", "api/users/list", "--reveal"]);
        assert!(
            out.stdout.contains("api_key=k-very-secret-1"),
            "{}",
            out.stdout
        );
        // `local` has no BASE: the placeholder stays.
        let out = verb(&env, &["show", "api/ping", "--profile", "local"]);
        assert!(
            out.stdout.starts_with("GET {{BASE}}/ping"),
            "{}",
            out.stdout
        );
        let out = verb(&env, &["show", "api/ping", "--var", "BASE=http://v.test"]);
        assert!(
            out.stdout.starts_with("GET http://v.test/ping"),
            "{}",
            out.stdout
        );
        let out = verb(&env, &["show", "api/admin/purge"]);
        assert!(
            out.notes.iter().any(|n| n.contains("token preset JWT")),
            "{:?}",
            out.notes
        );
        assert_eq!(verb(&env, &["show", "api/users/nope"]).code(), 1);
        assert_eq!(verb(&env, &["show", "api", "--profile", "nope"]).code(), 1);
    }

    /// `http send`: the body on stdout as received, the status on stderr;
    /// `-i` adds the headers; a 500 is exit 0, exit 1 with `--fail`; the
    /// preset's token went out. Then `http history` lists the sends and a
    /// query matches a word of a response body; `history show` reads one.
    #[test]
    fn send_then_history() {
        let fx = Fixture::new();
        let env = fx.env();
        let out = verb(&env, &["send", "api/users/list"]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert_eq!(out.stdout, r#"{"users":["zebra-crossing"],"n":1}"#);
        assert!(
            out.notes.iter().any(|n| n.starts_with("HTTP 200 OK  ")),
            "{:?}",
            out.notes
        );
        let out = verb(&env, &["send", "api/users/list", "-i"]);
        assert!(out.stdout.starts_with("HTTP 200 OK"), "{}", out.stdout);
        assert!(out.stdout.contains("x-test: yes\n"), "{}", out.stdout);
        assert!(
            out.stdout
                .ends_with("\n\n{\"users\":[\"zebra-crossing\"],\"n\":1}")
        );
        // A terminal gets the body pretty-printed.
        let tty = CliEnv {
            tty: true,
            ..fx.env()
        };
        let out = verb(&tty, &["send", "api/ping"]);
        assert!(out.stdout.starts_with("{\n  \"users\""), "{}", out.stdout);

        let out = verb(&env, &["send", "api/admin/purge"]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        let out = verb(&env, &["send", "api/admin/purge", "--fail"]);
        assert_eq!(out.code(), 1, "{:?}", out.notes);
        assert!(out.notes.last().unwrap().contains("500 (--fail)"));
        assert_eq!(
            fx.seen
                .token_calls
                .load(std::sync::atomic::Ordering::SeqCst),
            1,
            "the preset's token fetched once, cached for the second send"
        );

        let out = verb(&env, &["history", "--json"]);
        let rows = out.value.as_array().unwrap();
        assert_eq!(rows.len(), 5, "{}", out.stdout);
        assert_eq!(rows[0]["request"], "api/purge");
        assert_eq!(rows[4]["request"], "api/list");
        let out = verb(&env, &["history", "-n", "2"]);
        assert_eq!(out.stdout.lines().count(), 2, "{}", out.stdout);
        // `crossing` is only in the response bodies (full text).
        let out = verb(&env, &["history", "crossing", "--json"]);
        let hits = out.value.as_array().unwrap();
        assert_eq!(hits.len(), 3, "{}", out.stdout);
        assert!(hits.iter().all(|h| h["status"] == 200));
        let id = hits[0]["id"].to_string();
        let out = verb(&env, &["history", "show", &id]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert!(out.stdout.contains("HTTP 200 OK"), "{}", out.stdout);
        assert!(
            out.stdout
                .ends_with("{\"users\":[\"zebra-crossing\"],\"n\":1}\n")
        );
        assert_eq!(verb(&env, &["history", "show", "1"]).code(), 1);
        // A refused connection fails (exit 1), with no data on stdout.
        let out = verb(
            &env,
            &["send", "api/ping", "--var", "BASE=http://127.0.0.1:9"],
        );
        assert_eq!(out.code(), 1, "{:?}", out.notes);
        assert!(out.stdout.is_empty());
    }

    /// The secrets of the history entry [`put_secret_entry`] stores.
    const ENTRY_SECRETS: &[&str] = &[
        "xyz-q", "abc123", "c00kie", "hk-777", "pw-123", "sc-999", "st-zzz",
    ];

    /// One history entry holding a secret in every place `history show`
    /// masks: the URL's query, a request `Authorization` / `Cookie` /
    /// `X-Api-Key`, a JSON request body's `password`, a response
    /// `Set-Cookie`, a JSON response body's `session_token`. Its id.
    fn put_secret_entry(kv: &Arc<dyn KvStore>) -> i64 {
        let id: i64 = 1_730_000_000_000_000;
        let url = "https://api.example/me?api_key=xyz-q&page=2";
        let row = json!({
            "ts": id,
            "method": "POST",
            "url": url,
            "status": 200,
            "elapsed_ms": 12,
            "size_bytes": 60,
            "request_name": "api/me",
            "env_name": "dev",
            "collection": "api",
            "request": {
                "name": "me",
                "method": "POST",
                "url": url,
                "headers": [
                    { "key": "Authorization", "value": "Bearer abc123", "enabled": true },
                    { "key": "Cookie", "value": "sid=c00kie", "enabled": true },
                    { "key": "X-Api-Key", "value": "hk-777", "enabled": true },
                    { "key": "Accept", "value": "application/json", "enabled": true },
                ],
                "body": "{\"user\":\"me\",\"password\":\"pw-123\"}",
            },
            "response": {
                "status_text": "OK",
                "headers": [["Set-Cookie", "sid=sc-999; Path=/"], ["Content-Type", "application/json"]],
                "body_cut": false,
            },
        });
        kv.put(
            kludge_storage::HTTP_HISTORY_TABLE,
            &id.to_be_bytes(),
            row.to_string().as_bytes(),
        )
        .unwrap();
        kv.put(
            kludge_storage::HTTP_HISTORY_BODY_TABLE,
            &id.to_be_bytes(),
            br#"{"user":"me","session_token":"st-zzz","n":1}"#,
        )
        .unwrap();
        id
    }

    /// The last request path the fixture's server saw.
    fn last_path(fx: &Fixture) -> String {
        fx.seen.requests.lock().unwrap().last().unwrap().0.clone()
    }

    /// Every history row keeps the URL as it went on the wire - the Params
    /// rows in its query, `{{VARS}}` resolved - for a request made in the
    /// tree, one from `import --curl` and one from a Postman `url.raw`;
    /// `history` / `history show` (and `send --json`) mask its secret query
    /// value unless `--reveal`, and the full-text index never holds it.
    #[test]
    fn history_keeps_the_query_as_sent_and_masks_it_unless_revealed() {
        let fx = Fixture::new();
        let env = fx.env();
        let base = EnvStore::new(fx.kv.clone())
            .load("dev")
            .unwrap()
            .unwrap()
            .lookup("BASE")
            .unwrap()
            .value
            .clone();
        // A request whose query is its Params table.
        let mut login = kludge_tab_http::SavedRequest {
            name: "login".into(),
            method: "GET".into(),
            url: "{{BASE}}/login".into(),
            timeout_ms: 10_000,
            ..kludge_tab_http::SavedRequest::default()
        };
        for (k, v, on) in [
            ("api_key", "{{API_KEY}}", true),
            ("page", "2", true),
            ("off", "x", false),
        ] {
            login.params.push(kludge_tab_http::KvPair {
                key: k.into(),
                value: v.into(),
                enabled: on,
                secret: false,
            });
        }
        let mut auth = kludge_tab_http::Collection {
            name: "auth".into(),
            requests: vec![login],
            ..kludge_tab_http::Collection::default()
        };
        auth.normalize();
        fx.kv
            .put(
                "http/collections",
                b"auth",
                &serde_json::to_vec(&auth).unwrap(),
            )
            .unwrap();
        let sent = format!("{base}/login?api_key=k-very-secret-1&page=2");
        let shown = format!("{base}/login?api_key=********&page=2");

        let out = verb(&env, &["send", "auth/login", "--json"]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert_eq!(last_path(&fx), "/login?api_key=k-very-secret-1&page=2");
        assert_eq!(out.value["url"], json!(shown), "send --json masks it");
        assert!(!out.stdout.contains("k-very-secret-1"), "{}", out.stdout);
        let id = out.value["history_id"].as_i64().unwrap();

        // `history show`: masked, plain and --json; --reveal shows it.
        let out = verb(&env, &["history", "show", &id.to_string()]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert!(
            out.stdout.starts_with(&format!("GET {shown}  (")),
            "{}",
            out.stdout
        );
        assert!(!out.stdout.contains("k-very-secret-1"), "{}", out.stdout);
        assert!(
            out.notes.iter().any(|n| n.contains("--reveal")),
            "{:?}",
            out.notes
        );
        let out = verb(&env, &["history", "show", &id.to_string(), "--json"]);
        assert_eq!(out.value["url"], json!(shown));
        assert_eq!(out.value["masked"], json!(true));
        let out = verb(&env, &["history", "show", &id.to_string(), "--reveal"]);
        assert!(
            out.stdout.starts_with(&format!("GET {sent}  (")),
            "{}",
            out.stdout
        );
        let out = verb(
            &env,
            &["history", "show", &id.to_string(), "--reveal", "--json"],
        );
        assert_eq!(out.value["url"], json!(sent));
        assert_eq!(out.value["masked"], json!(false));

        // The same through `import --curl` (the query becomes Params).
        let curl = format!("curl '{base}/login?api_key=abc-curl-9&page=2'");
        let out = verb(
            &env,
            &[
                "import",
                "--curl",
                &curl,
                "--collection",
                "pluck",
                "--name",
                "curl-login",
            ],
        );
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        let out = verb(&env, &["send", "pluck/curl-login"]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert_eq!(last_path(&fx), "/login?api_key=abc-curl-9&page=2");

        // And through a Postman collection's `url.raw`.
        let pm = fx.dir.join("pm.postman_collection.json");
        std::fs::write(
            &pm,
            json!({
                "info": {
                    "name": "pm",
                    "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
                },
                "item": [{
                    "name": "pm-login",
                    "request": {
                        "method": "GET",
                        "url": {"raw": "{{BASE}}/login?api_key={{API_KEY}}&page=2"}
                    }
                }]
            })
            .to_string(),
        )
        .unwrap();
        kludge_tab_http::import::import_into_store(&fx.kv, &pm, false).unwrap();
        let out = verb(&env, &["send", "pm/pm-login"]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert_eq!(last_path(&fx), "/login?api_key=k-very-secret-1&page=2");

        // The rows as stored (newest first): every URL as sent.
        let stored = kludge_tab_http::history_headless(&*fx.kv, 10, "", true);
        let urls: Vec<&str> = stored.iter().map(|r| r.url.as_str()).collect();
        let curl_sent = format!("{base}/login?api_key=abc-curl-9&page=2");
        assert_eq!(urls, [sent.as_str(), curl_sent.as_str(), sent.as_str()]);
        // The list masks each one; --reveal shows them.
        let out = verb(&env, &["history", "--json"]);
        for r in out.value.as_array().unwrap() {
            let u = r["url"].as_str().unwrap();
            assert!(u.ends_with("/login?api_key=********&page=2"), "{u}");
            assert_eq!(r["masked"], json!(true));
        }
        let out = verb(&env, &["history"]);
        assert!(
            !out.stdout.contains("k-very-secret-1") && !out.stdout.contains("abc-curl-9"),
            "{}",
            out.stdout
        );
        let out = verb(&env, &["history", "--reveal"]);
        assert!(out.stdout.contains(&curl_sent), "{}", out.stdout);

        // Full text still finds the rows - never by the secret.
        let ts = fx.kv.text_search().unwrap();
        let n = |q: &str| ts.search("http/history", q, 10).unwrap().len();
        assert_eq!(n("login page"), 3);
        assert_eq!(n("api_key"), 3);
        assert_eq!(n("very secret"), 0, "the secret is not indexed");
        assert_eq!(n("abc curl"), 0);
        assert_eq!(
            verb(&env, &["history", "login"])
                .value
                .as_array()
                .unwrap()
                .len(),
            3
        );
        let out = verb(&env, &["history", "abc-curl-9", "--json"]);
        assert!(out.value.as_array().unwrap().is_empty(), "{:?}", out.value);
    }

    /// `show` masks a JSON body's secret fields in place (and a form
    /// body's), plain and `--json` (`masked: true`); `--reveal` shows them.
    #[test]
    fn show_masks_the_body_unless_revealed() {
        let fx = Fixture::new();
        let env = fx.env();
        let mut create = kludge_tab_http::SavedRequest {
            name: "create".into(),
            method: "POST".into(),
            url: "{{BASE}}/users".into(),
            body_kind: kludge_tab_http::BodyKind::Json,
            body: "{\n  \"user\": \"me\",\n  \"password\": \"pw-plain-77\"\n}".into(),
            ..kludge_tab_http::SavedRequest::default()
        };
        create.timeout_ms = 10_000;
        let mut form = create.clone();
        form.name = "form".into();
        form.body_kind = kludge_tab_http::BodyKind::Form;
        form.body = String::new();
        for (k, v) in [("user", "me"), ("client_secret", "cs-form-5")] {
            form.body_form.push(kludge_tab_http::KvPair {
                key: k.into(),
                value: v.into(),
                enabled: true,
                secret: false,
            });
        }
        let mut c = kludge_tab_http::Collection {
            name: "bodies".into(),
            requests: vec![create, form],
            ..kludge_tab_http::Collection::default()
        };
        c.normalize();
        fx.kv
            .put(
                "http/collections",
                b"bodies",
                &serde_json::to_vec(&c).unwrap(),
            )
            .unwrap();

        let out = verb(&env, &["show", "bodies/create"]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert!(
            out.stdout
                .ends_with("\n{\n  \"user\": \"me\",\n  \"password\": \"********\"\n}\n"),
            "the layout kept: {}",
            out.stdout
        );
        assert!(!out.stdout.contains("pw-plain-77"));
        assert!(
            out.notes.iter().any(|n| n.contains("--reveal")),
            "{:?}",
            out.notes
        );
        let out = verb(&env, &["show", "bodies/create", "--json"]);
        assert_eq!(
            out.value["body"],
            json!("{\n  \"user\": \"me\",\n  \"password\": \"********\"\n}")
        );
        assert_eq!(out.value["masked"], json!(true));
        let out = verb(&env, &["show", "bodies/create", "--reveal"]);
        assert!(
            out.stdout.contains("\"password\": \"pw-plain-77\""),
            "{}",
            out.stdout
        );
        let out = verb(&env, &["show", "bodies/create", "--reveal", "--json"]);
        assert!(out.value["body"].as_str().unwrap().contains("pw-plain-77"));
        assert_eq!(out.value["masked"], json!(false));

        let out = verb(&env, &["show", "bodies/form"]);
        assert!(
            out.stdout.ends_with("\nuser=me&client_secret=********\n"),
            "{}",
            out.stdout
        );
        let out = verb(&env, &["show", "bodies/form", "--reveal"]);
        assert!(
            out.stdout.contains("client_secret=cs-form-5"),
            "{}",
            out.stdout
        );
    }

    /// `history show` masks as `show` does - the query, the credential and
    /// secret-named headers (an `Authorization` keeping its scheme), the
    /// JSON bodies' secret fields in place - plain and `--json` (with
    /// `masked`), with a note; `--reveal` shows every value, `masked:
    /// false`, no note. The list masks its URL and its snippet the same.
    #[test]
    fn history_masks_headers_bodies_and_the_query_unless_revealed() {
        let fx = Fixture::new();
        let env = fx.env();
        let id = put_secret_entry(&fx.kv).to_string();
        let leaks = |what: &str, s: &str| {
            for secret in ENTRY_SECRETS {
                assert!(!s.contains(secret), "{what}: {secret} leaked:\n{s}");
            }
        };

        let out = verb(&env, &["history", "show", &id]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        for want in [
            "POST https://api.example/me?api_key=********&page=2  (",
            "\nAuthorization: Bearer ********\n",
            "\nCookie: ********\n",
            "\nX-Api-Key: ********\n",
            "\nAccept: application/json\n",
            "\n{\"user\":\"me\",\"password\":\"********\"}\n",
            "\nSet-Cookie: ********\n",
            "\nContent-Type: application/json\n",
            "\n{\"user\":\"me\",\"session_token\":\"********\",\"n\":1}\n",
        ] {
            assert!(out.stdout.contains(want), "{want:?} in\n{}", out.stdout);
        }
        leaks("show", &out.stdout);
        assert!(
            out.notes.iter().any(|n| n == HISTORY_MASKED_NOTE),
            "{:?}",
            out.notes
        );

        let out = verb(&env, &["history", "show", &id, "--json"]);
        let v = &out.value;
        assert_eq!(v["masked"], true);
        assert_eq!(v["url"], "https://api.example/me?api_key=********&page=2");
        assert_eq!(
            v["request_headers"][0],
            json!(["Authorization", "Bearer ********"])
        );
        assert_eq!(
            v["request_headers"][3],
            json!(["Accept", "application/json"])
        );
        assert_eq!(v["response_headers"][0], json!(["Set-Cookie", "********"]));
        assert_eq!(
            v["request_body"],
            "{\"user\":\"me\",\"password\":\"********\"}"
        );
        assert_eq!(
            v["body"],
            "{\"user\":\"me\",\"session_token\":\"********\",\"n\":1}"
        );
        leaks("show --json", &out.stdout);

        for args in [
            &["history", "show", &id, "--reveal"][..],
            &["history", "show", &id, "--reveal", "--json"][..],
        ] {
            let out = verb(&env, args);
            assert_eq!(out.code(), 0, "{:?}", out.notes);
            for secret in ENTRY_SECRETS {
                assert!(
                    out.stdout.contains(secret),
                    "{args:?}: {secret} shown:\n{}",
                    out.stdout
                );
            }
            assert!(
                !out.notes.iter().any(|n| n.contains("masked")),
                "{:?}",
                out.notes
            );
        }
        let out = verb(&env, &["history", "show", &id, "--reveal", "--json"]);
        assert_eq!(out.value["masked"], false);

        // The list: the URL, and a body match's snippet.
        let out = verb(&env, &["history"]);
        assert!(
            out.stdout.contains("api_key=********&page=2"),
            "{}",
            out.stdout
        );
        leaks("history", &out.stdout);
        assert!(
            out.notes.iter().any(|n| n == HISTORY_MASKED_NOTE),
            "{:?}",
            out.notes
        );
        let out = verb(&env, &["history", "zzz", "--json"]);
        let rows = out.value.as_array().unwrap();
        assert_eq!(rows.len(), 1, "{}", out.stdout);
        assert_eq!(rows[0]["masked"], true);
        let snippet = rows[0]["snippet"].as_str().expect("a body match's snippet");
        assert!(snippet.contains("session_token"), "{snippet}");
        leaks("history --json", &out.stdout);
        let out = verb(&env, &["history", "zzz", "--json", "--reveal"]);
        let rows = out.value.as_array().unwrap();
        assert_eq!(rows[0]["masked"], false);
        assert!(rows[0]["url"].as_str().unwrap().contains("api_key=xyz-q"));
        assert!(
            rows[0]["snippet"].as_str().unwrap().contains("st-"),
            "{}",
            out.stdout
        );
        let out = verb(&env, &["history", "--reveal"]);
        assert!(out.stdout.contains("api_key=xyz-q"), "{}", out.stdout);
        assert!(out.notes.is_empty(), "{:?}", out.notes);
    }

    /// `http token` returns the preset's token; a second call within its
    /// expiry asks the endpoint nothing and says `cache` with `--json`.
    #[test]
    fn token_is_fetched_once_then_cached() {
        use std::sync::atomic::Ordering;
        let fx = Fixture::new();
        let env = fx.env();
        let out = verb(&env, &["token", "api/admin/purge"]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert_eq!(out.stdout, "tok-1-zz\n");
        assert_eq!(out.value["source"], "fetched");
        assert_eq!(fx.seen.token_calls.load(Ordering::SeqCst), 1);
        let out = verb(&env, &["token", "api/admin/purge", "--json"]);
        assert_eq!(out.value["source"], "cache");
        assert_eq!(out.value["token"], "tok-1-zz");
        assert!(out.value["expires_at"].as_i64().unwrap() > 0);
        assert_eq!(
            fx.seen.token_calls.load(Ordering::SeqCst),
            1,
            "no second fetch"
        );
        let out = verb(&env, &["token", "api/ping"]);
        assert_eq!(out.code(), 1);
        assert!(
            out.notes[0].contains("gives no bearer token"),
            "{:?}",
            out.notes
        );
    }

    /// `token <path>` and `token --preset` are one or the other (exit 2
    /// with the verb's help); `presets` takes no positional.
    #[test]
    fn token_preset_and_path_are_mutually_exclusive() {
        let p = |v: &str, a: &[&str]| parse_verb(v, &args(a));
        assert_eq!(
            p("token", &["--preset", "jwt", "--var", "A=1"])
                .unwrap()
                .verb,
            Verb::TokenPreset {
                prefix: "jwt".into()
            }
        );
        assert_eq!(
            p("token", &["api/x"]).unwrap().verb,
            Verb::Token {
                path: "api/x".into()
            }
        );
        assert_eq!(p("presets", &["--json"]).unwrap().verb, Verb::Presets);
        assert!(p("presets", &["x"]).is_err());
        assert!(p("token", &[]).is_err());
        let fx = Fixture::new();
        let env = fx.env();
        for line in [
            &["token", "api/admin/purge", "--preset", "JWT"][..],
            &["token"][..],
            &["token", "--preset"][..],
        ] {
            let out = verb(&env, line);
            assert_eq!(out.code(), crate::cli_out::EXIT_USAGE, "{line:?}");
            assert!(out.stdout.is_empty());
            assert!(
                out.notes.iter().any(|n| n.contains("--preset <PREFIX>")),
                "the verb's help: {:?}",
                out.notes
            );
        }
        assert_eq!(
            fx.seen
                .token_calls
                .load(std::sync::atomic::Ordering::SeqCst),
            0
        );
    }

    /// `http presets` lists the profile's presets (prefix, display name,
    /// grant, the token host - never a secret, the full URL or a token);
    /// it reads the cache for the expiry and fetches nothing.
    #[test]
    fn presets_list_the_profiles_presets_without_a_secret() {
        use std::sync::atomic::Ordering;
        let fx = Fixture::new();
        let env = fx.env();
        let out = verb(&env, &["presets", "--json"]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert_eq!(
            out.value,
            json!([{
                "prefix": "JWT", "name": "JWT", "grant": "client_credentials",
                "host": "127.0.0.1", "expires_at": 0
            }])
        );
        let text = verb(&env, &["presets"]);
        assert_eq!(text.stdout, "JWT  client_credentials  127.0.0.1  -\n");
        for o in [&out, &text] {
            let all = format!("{}{}", o.stdout, o.notes.join("\n"));
            for secret in ["cs-hidden-1", "client-1", "/token", "tok-"] {
                assert!(!all.contains(secret), "{secret} in {all}");
            }
        }
        assert_eq!(fx.seen.token_calls.load(Ordering::SeqCst), 0, "no fetch");

        // Once a token is cached, its expiry shows; still no fetch.
        assert_eq!(verb(&env, &["token", "--preset", "jwt"]).code(), 0);
        let out = verb(&env, &["presets", "--json"]);
        let exp = out.value[0]["expires_at"].as_i64().unwrap();
        assert!(exp > 0);
        let text = verb(&env, &["presets"]);
        assert!(
            text.stdout
                .starts_with("JWT  client_credentials  127.0.0.1  cached, ")
                && text.stdout.ends_with("m left\n"),
            "{}",
            text.stdout
        );
        assert!(!text.stdout.contains("tok-1-zz"));
        assert_eq!(fx.seen.token_calls.load(Ordering::SeqCst), 1);

        // A preset that does not resolve: listed, the missing key on stderr.
        let out = verb(&env, &["presets", "--var", "B2B_OAUTH_HOST=login.example"]);
        assert_eq!(out.code(), 0);
        let b2b: Vec<&str> = out
            .stdout
            .lines()
            .find(|l| l.starts_with("B2B"))
            .unwrap_or_default()
            .split_whitespace()
            .collect();
        assert_eq!(b2b, ["B2B", "-", "-", "-"], "{}", out.stdout);
        assert!(
            out.notes.iter().any(|n| n.contains("B2B_OAUTH_CLIENT_ID")),
            "{:?}",
            out.notes
        );
    }

    /// `token --preset` is the same token as `token <path>` for a request
    /// using that preset: one cache, one cache key - the second call
    /// fetches nothing. An unknown prefix names the profile's presets.
    #[test]
    fn token_preset_reuses_the_paths_cached_token() {
        use std::sync::atomic::Ordering;
        let fx = Fixture::new();
        let env = fx.env();
        let out = verb(&env, &["token", "api/admin/purge"]);
        assert_eq!(out.stdout, "tok-1-zz\n");
        let out = verb(&env, &["token", "--preset", "jwt", "--json"]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert_eq!(out.value["token"], "tok-1-zz");
        assert_eq!(out.value["source"], "cache");
        assert!(out.value["expires_at"].as_i64().unwrap() > 0);
        let out = verb(&env, &["token", "--preset", "JWT"]);
        assert_eq!(out.stdout, "tok-1-zz\n");
        assert_eq!(
            fx.seen.token_calls.load(Ordering::SeqCst),
            1,
            "one fetch for the path and both preset calls"
        );
        let out = verb(&env, &["token", "--preset", "AZURE"]);
        assert_eq!(out.code(), crate::cli_out::EXIT_FAILED);
        assert!(out.stdout.is_empty());
        assert!(
            out.notes[0].contains("no token preset `AZURE`")
                && out.notes[0].contains("the presets are JWT"),
            "{:?}",
            out.notes
        );
        // --var reaches the preset's inputs: a new cache key, a new fetch.
        let out = verb(
            &env,
            &["token", "--preset", "JWT", "--var", "JWT_OAUTH_SCOPE=api"],
        );
        assert_eq!(out.stdout, "tok-2-zz\n");
        assert_eq!(fx.seen.token_calls.load(Ordering::SeqCst), 2);
    }

    /// `http curl` / `http code` are the tab's `yc` / `yC`.
    #[test]
    fn curl_and_code() {
        let fx = Fixture::new();
        let env = fx.env();
        let out = verb(&env, &["curl", "api/users/get"]);
        assert!(out.stdout.starts_with("curl"), "{}", out.stdout);
        assert!(
            out.stdout.contains("X-Api-Key: k-very-secret-1"),
            "{}",
            out.stdout
        );
        let out = verb(&env, &["code", "api/users/get", "--lang", "go", "--json"]);
        assert_eq!(out.value["lang"], "go");
        assert!(out.value["code"].as_str().unwrap().contains("net/http"));
    }

    /// `http hurl`: the file on stdout (`{{KEY}}` kept, the preset's token a
    /// variable, no profile secret), `-o` writes it. `--run` with a fake
    /// `hurl` first on the profile's `PATH` (its `[env]` part - so the
    /// child got `apply_env`): it gets `--test`, then its own arguments
    /// after `--`; a 0600 variables file holding the token and `BASE`; no
    /// secret in argv; the variables file and the temp `.hurl` are gone
    /// afterwards. hurl failing is exit 1; no hurl says how to get one.
    #[test]
    fn hurl_exports_and_runs_a_fake_hurl() {
        use kludge_storage::Section;
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::Ordering;
        let fx = Fixture::new();
        let env = fx.env();
        let out = verb(&env, &["hurl", "api/admin/purge"]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert!(
            out.stdout
                .contains("DELETE {{BASE}}/fail\nAuthorization: Bearer {{kludge_token}}\n"),
            "{}",
            out.stdout
        );
        let all = verb(&env, &["hurl", "api"]);
        for secret in ["k-very-secret-1", "cs-hidden-1"] {
            assert!(!all.stdout.contains(secret), "{}", all.stdout);
        }
        let out = verb(&env, &["hurl", "api", "-o", "api.hurl", "--json"]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert_eq!(
            std::fs::read_to_string(fx.dir.join("api.hurl")).unwrap(),
            all.stdout
        );
        assert!(
            out.notes.last().unwrap().ends_with("api.hurl"),
            "{:?}",
            out.notes
        );

        // A fake hurl that records what it got.
        let bin = fx.dir.join("bin");
        let seen = fx.dir.join("seen");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&seen).unwrap();
        let script = format!(
            "#!/bin/sh\n\
             d='{}'\n\
             : > \"$d/argv\"\n\
             for a in \"$@\"; do printf '%s\\n' \"$a\" >> \"$d/argv\"; done\n\
             prev=''\n\
             for a in \"$@\"; do\n\
             \x20 if [ \"$prev\" = '--variables-file' ]; then\n\
             \x20   cp \"$a\" \"$d/vars\"\n\
             \x20   printf '%s\\n' \"$a\" > \"$d/varpath\"\n\
             \x20   stat -f %Lp \"$a\" > \"$d/mode\" 2>/dev/null || stat -c %a \"$a\" > \"$d/mode\"\n\
             \x20 fi\n\
             \x20 prev=\"$a\"\n\
             done\n\
             printf '%s\\n' \"$KLUDGE_HURL_PROBE\" > \"$d/env\"\n\
             exit \"${{FAKE_HURL_EXIT:-0}}\"\n",
            seen.display()
        );
        let hurl = bin.join("hurl");
        std::fs::write(&hurl, script).unwrap();
        std::fs::set_permissions(&hurl, std::fs::Permissions::from_mode(0o755)).unwrap();
        let envs = EnvStore::new(fx.kv.clone());
        let set_env = |pairs: &[(&str, &str)]| {
            let mut dev = envs.load("dev").unwrap().unwrap();
            for (k, v) in pairs {
                dev.set(Section::Env, k, v);
            }
            envs.save(&dev).unwrap();
        };
        set_env(&[
            ("PATH", &format!("{}:/usr/bin:/bin", bin.display())),
            ("KLUDGE_HURL_PROBE", "from-the-profile"),
        ]);
        let out = verb(
            &env,
            &[
                "hurl",
                "api/admin/purge",
                "--run",
                "--json",
                "--",
                "--very-verbose",
            ],
        );
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        let read = |f: &str| std::fs::read_to_string(seen.join(f)).unwrap();
        let argv: Vec<String> = read("argv").lines().map(String::from).collect();
        assert_eq!(argv[0], "--test", "{argv:?}");
        assert_eq!(argv[1], "--variables-file", "{argv:?}");
        assert!(argv.contains(&"--very-verbose".to_string()), "{argv:?}");
        let token = "tok-1-zz";
        for a in &argv {
            for secret in [token, "k-very-secret-1", "cs-hidden-1"] {
                assert!(!a.contains(secret), "a secret in argv: {argv:?}");
            }
        }
        let vars = read("vars");
        assert!(vars.contains(&format!("kludge_token={token}\n")), "{vars}");
        assert!(vars.contains("BASE=http://127.0.0.1:"), "{vars}");
        assert_eq!(read("mode").trim(), "600");
        assert!(!std::path::Path::new(read("varpath").trim()).exists());
        assert!(!std::path::Path::new(argv.last().unwrap()).exists());
        assert_eq!(read("env").trim(), "from-the-profile");
        assert_eq!(out.value["exit_code"], 0);
        assert_eq!(out.value["variables"], json!(["kludge_token", "BASE"]));
        assert_eq!(fx.seen.token_calls.load(Ordering::SeqCst), 1);

        // hurl failing: exit 1.
        set_env(&[("FAKE_HURL_EXIT", "3")]);
        let out = verb(&env, &["hurl", "api/admin/purge", "--run"]);
        assert_eq!(out.code(), 1, "{:?}", out.notes);
        assert_eq!(out.notes.last().unwrap(), "http hurl: hurl exited 3");
        // No hurl at all.
        set_env(&[("PATH", "/nonexistent-kludge-bin")]);
        let out = verb(&env, &["hurl", "api/admin/purge", "--run"]);
        assert_eq!(out.code(), 1, "{:?}", out.notes);
        assert_eq!(
            out.notes,
            [format!("http hurl: {}", kludge_tab_http::HURL_MISSING)]
        );
    }

    /// Providers over the Adapt mocks: the names under the prefix as the
    /// tab lists them (`not-a-provider` is a key under the prefix too, so
    /// it is listed - the tab's row shows it the same way); a saved entry
    /// is marked and its body wins in `show`; `send --provider` sends the
    /// filled body (the server records it) and saves nothing.
    #[cfg(feature = "tab-cloud")]
    #[test]
    fn providers_list_show_and_send() {
        let fx = Fixture::new();
        let env = fx.env();
        let out = verb(&env, &["providers", "--json"]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        let names: Vec<&str> = out
            .value
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "not-a-provider",
                "provider-000",
                "provider-001",
                "provider-002",
                "provider-003"
            ]
        );
        let out = verb(&env, &["providers", "001"]);
        assert_eq!(out.stdout, "provider-001\n");
        // From the schema: the sample input.
        let out = verb(&env, &["providers", "show", "provider-001", "--json"]);
        assert_eq!(out.value["source"], "schema", "{}", out.stdout);
        assert!(out.stdout.contains("provider-001"));
        // A saved entry is marked and wins.
        let entry = json!({"v": 1, "name": "provider-002", "body": "{\"input\":{\"saved\":true}}", "header": null, "saved_at": 1});
        fx.kv
            .put(
                "http/providers",
                b"provider-002",
                entry.to_string().as_bytes(),
            )
            .unwrap();
        let out = verb(&env, &["providers"]);
        assert!(
            out.stdout.lines().any(|l| l == "provider-002    saved"),
            "{}",
            out.stdout
        );
        let out = verb(&env, &["providers", "show", "provider-002"]);
        assert_eq!(out.stdout, "{\"input\":{\"saved\":true}}\n");
        assert!(
            out.notes[0].ends_with("body from the saved"),
            "{:?}",
            out.notes
        );

        let before = fx.kv.get("http/collections", b"providers").unwrap();
        let out = verb(
            &env,
            &[
                "send",
                "providers/runprovider",
                "--provider",
                "provider-001",
            ],
        );
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        let reqs = fx.seen.requests.lock().unwrap().clone();
        let (path, body) = reqs.last().unwrap();
        assert_eq!(path, "/runprovider");
        assert!(
            body.contains("\"providername\": \"provider-001\""),
            "{body}"
        );
        assert_eq!(
            fx.kv.get("http/collections", b"providers").unwrap(),
            before,
            "the collection is not saved"
        );
        let out = verb(
            &env,
            &[
                "send",
                "providers/runprovider",
                "--provider",
                "provider-002",
            ],
        );
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        let body = fx.seen.requests.lock().unwrap().last().unwrap().1.clone();
        assert_eq!(body, "{\"input\":{\"saved\":true}}");
    }

    /// 8.4, `providers save <name> -` (Pluck's contract): the body from
    /// stdin is the entry `providers show` then reads as `saved`, `{{KEY}}`
    /// kept, one trailing newline dropped; the output never holds the
    /// body; a replace keeps the old header and says so; a name that is
    /// neither listed nor saved is exit 1, an empty body / a terminal /
    /// no `-` exit 2; a saved entry needs no Valkey; a running server is
    /// the route.
    #[cfg(feature = "tab-cloud")]
    #[test]
    fn providers_save_reads_stdin_and_keeps_the_header() {
        use crate::stdin_query::tests::Piped;
        let fx = Fixture::new();
        let env = fx.env();
        let save = |env: &CliEnv, args: &[&str], stdin: &str| {
            let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            run_verb_in(env, &args, &mut Piped::new(stdin))
        };
        let body = r#"{"input":{"token":"{{API_KEY}}","secret":"hunter2-body"}}"#;
        let out = save(
            &env,
            &["providers", "save", "provider-001", "-", "--json"],
            &format!("{body}\n"),
        );
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert_eq!(
            out.value,
            json!({"name": "provider-001", "saved": true, "replaced": false, "bytes": body.len()})
        );
        assert!(!out.stdout.contains("hunter2"), "{}", out.stdout);
        assert!(out.notes.iter().all(|n| !n.contains("hunter2")), "{:?}", out.notes);
        let shown = verb(&env, &["providers", "show", "provider-001", "--json"]);
        assert_eq!(shown.value["source"], "saved");
        assert_eq!(shown.value["body"], body);
        let listed = verb(&env, &["providers"]);
        assert!(
            listed.stdout.lines().any(|l| l == "provider-001    saved"),
            "{}",
            listed.stdout
        );

        // A replace keeps the header the entry had (the tab's `s` wrote it).
        let mut row: serde_json::Value = serde_json::from_slice(
            &fx.kv.get("http/providers", b"provider-001").unwrap().unwrap(),
        )
        .unwrap();
        row["header"] = json!("{\"user\":\"me\"}");
        fx.kv
            .put("http/providers", b"provider-001", row.to_string().as_bytes())
            .unwrap();
        let out = save(&env, &["providers", "save", "provider-001", "-"], "{}");
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert_eq!(out.stdout, "provider provider-001: entry replaced (2 bytes)\n");
        let row: serde_json::Value = serde_json::from_slice(
            &fx.kv.get("http/providers", b"provider-001").unwrap().unwrap(),
        )
        .unwrap();
        assert_eq!((row["body"].as_str(), row["header"].as_str()), (Some("{}"), Some("{\"user\":\"me\"}")));
        assert_eq!((row["v"].as_u64(), row["name"].as_str()), (Some(1), Some("provider-001")));

        // Not a provider: exit 1, nothing written.
        let out = save(&env, &["providers", "save", "nope", "-"], "{}");
        assert_eq!(out.code(), 1);
        assert_eq!(out.notes, ["kludge: http providers save: provider nope: not a provider"]);
        assert!(fx.kv.get("http/providers", b"nope").unwrap().is_none());

        // Exit 2: an empty body, a terminal, no `-`, something else.
        let out = save(&env, &["providers", "save", "provider-003", "-"], " \n");
        assert_eq!(out.code(), 2);
        assert_eq!(
            out.notes,
            ["kludge: http providers save: provider provider-003: the body is empty"]
        );
        let mut tty = Piped::new("{}");
        tty.tty = true;
        let args: Vec<String> = ["providers", "save", "provider-003", "-"]
            .iter()
            .map(|a| a.to_string())
            .collect();
        let out = run_verb_in(&env, &args, &mut tty);
        assert_eq!((out.code(), tty.reads), (2, 0));
        assert_eq!(out.notes, [format!("{SAVE_PREFIX}{SAVE_STDIN_IS_TERMINAL}")]);
        for bad in [
            &["providers", "save", "provider-003"][..],
            &["providers", "save", "provider-003", "body"],
            &["providers", "save"],
        ] {
            assert_eq!(save(&env, bad, "{}").code(), 2, "{bad:?}");
        }
        assert!(fx.kv.get("http/providers", b"provider-003").unwrap().is_none());

        // A saved entry needs no Valkey.
        let offline = CliEnv {
            valkey: None,
            ..fx.env()
        };
        let out = save(&offline, &["providers", "save", "provider-001", "-"], "{\"a\":1}");
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        let out = save(&offline, &["providers", "save", "provider-002", "-"], "{}");
        assert_eq!(out.code(), 1);
        assert!(out.notes[0].contains("could not be listed"), "{:?}", out.notes);

        // With a server running the save goes through it.
        let served = CliEnv {
            server: true,
            ..fx.env()
        };
        assert_eq!(ProviderSaver::of(&served), ProviderSaver::Server);
        assert_eq!(ProviderSaver::of(&env), ProviderSaver::Store);
    }

    /// The parsed save never shows the body (its `Debug` is the length).
    #[test]
    fn a_parsed_provider_save_never_shows_the_body() {
        let mut cmd = parse_verb(
            "providers",
            &["save".to_string(), "p".to_string(), "-".to_string()],
        )
        .unwrap();
        resolve_provider_body(
            &mut cmd,
            &mut crate::stdin_query::tests::Piped::new("{\"t\":\"hunter2\"}"),
        )
        .unwrap();
        let shown = format!("{cmd:?}");
        assert!(shown.contains("ProviderSave") && !shown.contains("hunter2"), "{shown}");
    }

    /// Without the Cloud addon (no reader) the providers verbs say so.
    #[test]
    fn providers_without_the_cloud_addon() {
        let fx = Fixture::new();
        let env = CliEnv {
            valkey: None,
            ..fx.env()
        };
        let out = verb(&env, &["providers"]);
        assert_eq!(out.code(), 1);
        assert_eq!(
            out.notes,
            ["http providers: providers (needs the Cloud addon)"]
        );
    }
}
