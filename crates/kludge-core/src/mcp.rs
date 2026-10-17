//! `kludge mcp` - the code index and the decision notes as an MCP server
//! over stdio (K3, `docs/plans/kg-slice-3.md` section 5), so issei (or
//! Claude Code, or Copilot in VS Code) retrieves exactly what the chat's
//! `!design` and `kludge kg` see.
//!
//! Transport: newline-delimited JSON-RPC 2.0 - one message per line,
//! UTF-8, no `Content-Length` framing (that is LSP's, not MCP's stdio
//! transport). Methods: `initialize`, `ping`, `tools/list`, `tools/call`;
//! any `notifications/*` (and any request without an `id`) gets no
//! reply; anything else is `-32601`; a line that is not JSON is `-32700`
//! with `id: null`, and the loop goes on.
//!
//! The tools are `kg_cmd`'s `*_out` functions: a result's text is what
//! the CLI prints, its `structuredContent` the `--json` value (wrapped in
//! an object when it is not one: MCP wants an object there). Reads open
//! the store directly and embed in this process (`kg_cmd::open_index`,
//! the first time a tool needs the index, so `initialize` is instant);
//! `add_decision` goes through the server when one runs
//! (`client::notes_add`), else the store. stdout carries nothing but
//! messages: `run` points fd 1 at stderr for everything else.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kludge_agents::index::{Index, canonical_root};
use serde_json::{Value, json};

use crate::kg_cmd::{self, Out};

/// The protocol versions this server speaks (answered as asked).
const PROTOCOLS: [&str; 3] = ["2024-11-05", "2025-03-26", "2025-06-18"];
/// Answered to a client asking for a version not in [`PROTOCOLS`].
const LATEST: &str = "2025-06-18";

/// JSON-RPC error codes.
const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

/// Hits `search_code` returns when `k` is not given, and at most.
const SEARCH_K: usize = 10;
const SEARCH_K_MAX: usize = 50;

/// Opens the index the first time a tool needs it.
pub(crate) type IndexOpener = Box<dyn FnOnce() -> Result<Arc<Index>, String> + Send>;
/// Writes one note; its id.
pub(crate) type NoteAdder = Box<dyn Fn(kludge_ipc::NoteDraft) -> Result<String, String> + Send>;

/// What the server needs from outside: injected so tests drive it over a
/// temp store with a fake embedder.
pub(crate) struct McpDeps {
    pub open_index: IndexOpener,
    pub add_note: NoteAdder,
    /// Relative `repo` / `root` arguments resolve against it.
    pub cwd: PathBuf,
}

/// The server's state across messages.
struct State {
    opener: Option<IndexOpener>,
    index: Option<Result<Arc<Index>, String>>,
    add_note: NoteAdder,
    cwd: PathBuf,
}

impl State {
    fn index(&mut self) -> Result<Arc<Index>, String> {
        if self.index.is_none() {
            let open = self
                .opener
                .take()
                .ok_or_else(|| "the index could not be opened".to_string())?;
            self.index = Some(open());
        }
        self.index.clone().unwrap_or_else(|| Err("no index".into()))
    }
}

/// Serve MCP over `reader` / `writer` until the reader ends.
pub(crate) fn serve(
    reader: impl BufRead,
    mut writer: impl Write,
    deps: McpDeps,
) -> std::io::Result<()> {
    let mut st = State {
        opener: Some(deps.open_index),
        index: None,
        add_note: deps.add_note,
        cwd: deps.cwd,
    };
    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(reply) = handle_line(&mut st, &line) {
            serde_json::to_writer(&mut writer, &reply)?;
            writer.write_all(b"\n")?;
            writer.flush()?;
        }
    }
    Ok(())
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn result(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// The reply to one line (`None`: a notification, or a response).
fn handle_line(st: &mut State, line: &str) -> Option<Value> {
    let msg: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            return Some(error(
                Value::Null,
                PARSE_ERROR,
                &format!("parse error: {e}"),
            ));
        }
    };
    match msg {
        Value::Array(batch) => {
            if batch.is_empty() {
                return Some(error(Value::Null, INVALID_REQUEST, "empty batch"));
            }
            let replies: Vec<Value> = batch.into_iter().filter_map(|m| handle(st, m)).collect();
            (!replies.is_empty()).then_some(Value::Array(replies))
        }
        m => handle(st, m),
    }
}

/// The reply to one message.
fn handle(st: &mut State, msg: Value) -> Option<Value> {
    let Value::Object(m) = msg else {
        return Some(error(
            Value::Null,
            INVALID_REQUEST,
            "not a JSON-RPC message",
        ));
    };
    let id = m.get("id").cloned();
    let Some(method) = m.get("method").and_then(Value::as_str) else {
        // A response to a request we never send, or junk with an id.
        if m.contains_key("result") || m.contains_key("error") {
            return None;
        }
        return Some(error(
            id.unwrap_or(Value::Null),
            INVALID_REQUEST,
            "no method",
        ));
    };
    // Notifications (no id) get no reply, whatever they are.
    let id = id?;
    let params = m.get("params").cloned().unwrap_or(Value::Null);
    Some(match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str);
            let version = asked.filter(|v| PROTOCOLS.contains(v)).unwrap_or(LATEST);
            result(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "kludge", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": "kludge's code index and decision notes: search_code / symbol for code, neighbourhood for a question's context packed to a token budget, why for a symbol's history, hub / deps for repo layout, add_decision to record a decision note linked to code.",
                }),
            )
        }
        "ping" => result(id, json!({})),
        "tools/list" => result(id, json!({ "tools": tools() })),
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Some(error(id, INVALID_PARAMS, "tools/call needs a tool name"));
            };
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match call(st, name, &args) {
                Some(r) => result(id, r),
                None => error(id, INVALID_PARAMS, &format!("unknown tool: {name}")),
            }
        }
        other => error(id, METHOD_NOT_FOUND, &format!("method not found: {other}")),
    })
}

/// `tools/list`'s tools, each with its JSON schema.
fn tools() -> Vec<Value> {
    let tool = |name: &str, description: &str, props: Value, required: &[&str]| {
        json!({
            "name": name,
            "description": description,
            "inputSchema": {
                "type": "object",
                "properties": props,
                "required": required,
            },
        })
    };
    let repo = json!({ "type": "string", "description": "Only this repo: an indexed root's path, or its name (the root's last directory)" });
    vec![
        tool(
            "search_code",
            "Hybrid search of the code index (vectors, full text, exact symbol names), best first. Rows: `fused  repo/path:start-end  kind qualname`.",
            json!({
                "query": { "type": "string", "description": "What to look for: words, or a symbol name" },
                "repo": repo,
                "k": { "type": "integer", "minimum": 1, "maximum": SEARCH_K_MAX, "description": "How many hits (default 10)" },
            }),
            &["query"],
        ),
        tool(
            "symbol",
            "Where a symbol is declared: exact qualname, else exact name, else a prefix; `path#name` narrows to files ending in `path`.",
            json!({
                "name": { "type": "string", "description": "A name, a qualname (Class.method) or path#name" },
                "repo": repo,
            }),
            &["name"],
        ),
        tool(
            "neighbourhood",
            "What kludge knows around a question, packed to a token budget cheapest first: decision notes (linked to the code first), other notes, one signature per symbol, each repo's hub, then the code chunks. Every section header names its source.",
            json!({
                "text": { "type": "string", "description": "The question" },
                "budget": { "type": "integer", "minimum": 0, "description": "Tokens to fill (default 2000; 0 = no cap)" },
                "repo": repo,
            }),
            &["text"],
        ),
        tool(
            "why",
            "Why a symbol is the way it is: the notes linking it (decisions), the notes naming it, what uses it and what it uses, and the commits that added or removed its name (git log -S).",
            json!({
                "symbol": { "type": "string", "description": "A name, Class.method, or repo:path#qualname when the name is ambiguous" },
                "repo": repo,
            }),
            &["symbol"],
        ),
        tool(
            "hub",
            "A repo's hub: package, languages, layout, entry points, the manifests' dependencies, which indexed repos depend on it. Every indexed repo's when no root is given.",
            json!({
                "root": { "type": "string", "description": "An indexed root's path or name; absent = all" },
            }),
            &[],
        ),
        tool(
            "deps",
            "Every `depends` edge between indexed repos: a repo whose dependency is another indexed repo's package.",
            json!({}),
            &[],
        ),
        tool(
            "add_decision",
            "Record a decision note (the decision template: Context, Options considered, Decision, Consequences, Links) linked to code, tagged decision; it shows in kludge's Notes tab, on the linked lines in its editor and in later neighbourhoods.",
            json!({
                "title": { "type": "string", "description": "The note's title; `Decision: ...` reads best" },
                "links": { "type": "array", "items": { "type": "string" }, "description": "Code the decision is about: repo:path#symbol (or repo:path)" },
                "body": { "type": "string", "description": "Markdown replacing the template's text (the links are added under ## Links)" },
                "tags": { "type": "array", "items": { "type": "string" } },
                "category": { "type": "string", "description": "Default: [notes] decisions_category" },
            }),
            &["title", "links"],
        ),
    ]
}

/// A tool's result: `text` and the structured value (an object).
fn tool_ok(text: String, value: Value) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": value,
    })
}

fn tool_err(reason: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": reason }],
        "isError": true,
    })
}

/// An [`Out`] as a tool result: the printed text (with the notes after
/// it), the value under `key` when it is not an object already.
fn from_out(out: Out, key: &str) -> Value {
    let mut text = out.stdout;
    for n in &out.notes {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(n);
        text.push('\n');
    }
    if out.failed {
        return tool_err(text.trim_end());
    }
    let value = match out.value {
        v @ Value::Object(_) => v,
        v => json!({ key: v }),
    };
    tool_ok(text, value)
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn strings_arg(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// A `repo` / `root` argument: a path (absolute, or relative to `cwd`)
/// that exists, else the name of an indexed root.
fn resolve_repo(index: &Index, cwd: &Path, s: &str) -> Result<PathBuf, String> {
    let p = cwd.join(s);
    if p.is_dir() {
        return Ok(canonical_root(&p));
    }
    index
        .indexed_roots()
        .into_iter()
        .find(|r| {
            r.file_name()
                .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(s))
        })
        .ok_or_else(|| format!("no indexed repo `{s}` (a path, or an indexed root's name)"))
}

/// Run one tool (`None`: no such tool).
fn call(st: &mut State, name: &str, args: &Value) -> Option<Value> {
    if name == "add_decision" {
        return Some(add_decision(st, args));
    }
    if !matches!(
        name,
        "search_code" | "symbol" | "neighbourhood" | "why" | "hub" | "deps"
    ) {
        return None;
    }
    let index = match st.index() {
        Ok(i) => i,
        Err(e) => return Some(tool_err(&format!("the code index: {e}"))),
    };
    let ix = index.as_ref();
    let repo = match str_arg(args, if name == "hub" { "root" } else { "repo" }) {
        Some(r) => match resolve_repo(ix, &st.cwd, r) {
            Ok(p) => Some(p),
            Err(e) => return Some(tool_err(&e)),
        },
        None => None,
    };
    let need = |key: &str| str_arg(args, key).ok_or_else(|| format!("{name}: `{key}` is required"));
    Some(match name {
        "search_code" => match need("query") {
            Ok(q) => {
                let k = args
                    .get("k")
                    .and_then(Value::as_u64)
                    .map_or(SEARCH_K, |k| (k as usize).clamp(1, SEARCH_K_MAX));
                from_out(kg_cmd::search_out(ix, q, repo.as_deref(), k, false), "hits")
            }
            Err(e) => tool_err(&e),
        },
        "symbol" => match need("name") {
            Ok(n) => from_out(kg_cmd::symbol_out(ix, n, repo.as_deref(), false), "symbols"),
            Err(e) => tool_err(&e),
        },
        "neighbourhood" => match need("text") {
            Ok(t) => {
                let budget = args
                    .get("budget")
                    .and_then(Value::as_u64)
                    .map_or(kg_cmd::DEFAULT_BUDGET, |b| b as usize);
                from_out(
                    kg_cmd::neighbourhood_out(ix, t, budget, None, repo.as_deref(), false),
                    "neighbourhood",
                )
            }
            Err(e) => tool_err(&e),
        },
        "why" => match need("symbol") {
            Ok(sym) => from_out(kg_cmd::why_out(ix, sym, repo.as_deref(), false), "why"),
            Err(e) => tool_err(&e),
        },
        "hub" => from_out(
            kg_cmd::hub_out(ix, repo.as_deref(), false),
            if repo.is_some() { "hub" } else { "hubs" },
        ),
        _ => from_out(kg_cmd::deps_out(ix, false), "edges"),
    })
}

/// `add_decision`: the decision template, the links, through `add_note`.
fn add_decision(st: &mut State, args: &Value) -> Value {
    let Some(title) = str_arg(args, "title") else {
        return tool_err("add_decision: `title` is required");
    };
    let draft = kludge_ipc::NoteDraft {
        title: title.to_string(),
        template: Some("decision".into()),
        links: strings_arg(args, "links")
            .into_iter()
            .map(|l| {
                l.trim_start_matches("[[")
                    .trim_end_matches("]]")
                    .to_string()
            })
            .collect(),
        tags: strings_arg(args, "tags"),
        category: str_arg(args, "category").map(str::to_string),
        body: args
            .get("body")
            .and_then(Value::as_str)
            .filter(|b| !b.trim().is_empty())
            .map(str::to_string),
    };
    let links = draft.links.clone();
    match (st.add_note)(draft) {
        Ok(id) => tool_ok(
            format!("added note {title} ({id})\n"),
            json!({ "id": id, "title": title, "links": links }),
        ),
        Err(e) => tool_err(&format!("add_decision: {e}")),
    }
}

/// Point fd 1 at stderr and hand back the real stdout, so nothing but
/// MCP messages can ever reach the client (a stray `println!` in a
/// dependency would otherwise corrupt the stream).
#[cfg(unix)]
fn protected_stdout() -> std::io::Result<std::fs::File> {
    use std::os::fd::FromRawFd;
    // SAFETY: dup / dup2 on the process's own standard descriptors; the
    // new descriptor is owned by the returned File alone.
    unsafe {
        let fd = libc::dup(1);
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        if libc::dup2(2, 1) < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(std::fs::File::from_raw_fd(fd))
    }
}

/// `kludge mcp [--help]`.
pub fn run(args: &[String]) -> color_eyre::Result<()> {
    if matches!(
        args.first().map(String::as_str),
        Some("--help" | "-h" | "help")
    ) {
        print_help();
        return Ok(());
    }
    if let Some(a) = args.first() {
        print_help();
        return Err(color_eyre::eyre::eyre!("mcp: unknown argument `{a}`"));
    }
    #[cfg(unix)]
    let out = protected_stdout()?;
    #[cfg(not(unix))]
    let out = std::io::stdout();
    let runtime = crate::runtime::Runtime::spawn();
    let rt = runtime.handle().clone();
    let cwd = std::env::current_dir()?;
    let deps = McpDeps {
        open_index: Box::new(move || {
            kg_cmd::open_index(rt)
                .map(|(ix, _)| Arc::new(ix))
                .map_err(|e| e.to_string())
        }),
        add_note: note_adder(runtime.handle().clone()),
        cwd,
    };
    eprintln!("kludge mcp {}: serving on stdio", env!("CARGO_PKG_VERSION"));
    serve(std::io::stdin().lock(), std::io::BufWriter::new(out), deps)?;
    Ok(())
}

/// `add_decision`'s writer: through the server when one runs (its
/// resident model embeds), else the store here.
#[cfg(feature = "tab-notes")]
fn note_adder(rt: tokio::runtime::Handle) -> NoteAdder {
    Box::new(move |draft| {
        if crate::server::server_running() {
            return crate::client::notes_add(draft).map_err(|e| e.to_string());
        }
        let (config, warning) = crate::config_cmd::cli_config().map_err(|e| e.to_string())?;
        if let Some(w) = warning {
            eprintln!("kludge: {w}");
        }
        let opened = crate::config_cmd::open_db().map_err(|e| e.to_string())?;
        let embed = Arc::new(kludge_agents::embeddings::EmbeddingClient::new(
            config.router.embeddings.clone(),
        ));
        crate::notes_cmd::add_with(
            opened.kv.clone(),
            opened.vec.clone(),
            embed,
            rt.clone(),
            &config.notes,
            draft,
        )
    })
}

/// Without the Notes tab only a running server (a full build) can write
/// the note.
#[cfg(not(feature = "tab-notes"))]
fn note_adder(_rt: tokio::runtime::Handle) -> NoteAdder {
    Box::new(|draft| {
        if crate::server::server_running() {
            return crate::client::notes_add(draft).map_err(|e| e.to_string());
        }
        Err("this kludge was built without the Notes tab (feature tab-notes)".into())
    })
}

fn print_help() {
    eprintln!(
        "kludge mcp - kludge's code index and decision notes as an MCP server (stdio)\n\
         \n\
         USAGE:\n  \
             kludge mcp        Serve MCP on stdin / stdout (newline-delimited JSON-RPC 2.0).\n\
         \n\
         TOOLS: search_code, symbol, neighbourhood, why, hub, deps, add_decision.\n\
         Reads open ~/.kludge/kludge.db directly and embed in this process\n\
         ([router.embeddings]; the bundled model loads on the first search);\n\
         add_decision writes through the server when one runs. Logs go to stderr.\n\
         \n\
         Claude Code:\n  \
             claude mcp add kludge -- kludge mcp\n\
         \n\
         VS Code / Copilot (.vscode/mcp.json):\n  \
             {{\"servers\":{{\"kludge\":{{\"type\":\"stdio\",\"command\":\"kludge\",\"args\":[\"mcp\"]}}}}}}\n\
         \n\
         Any other MCP client (stdio):\n  \
             command: kludge\n  \
             args: [\"mcp\"]"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use kludge_config::CoderIndexConfig;

    /// A fixture repo indexed over a temp store with the fake embedder.
    fn fixture(tag: &str) -> (Arc<Index>, Arc<kludge_storage::SqliteStore>, PathBuf) {
        let dir = crate::search::test_dir(tag);
        let r = dir.join("repo");
        std::fs::create_dir_all(&r).unwrap();
        std::fs::write(
            r.join("users.py"),
            "class UserRepo:\n    def find(self, uid):\n        return load_user(uid)\n\n\ndef load_user(uid):\n    return {'id': uid}\n",
        )
        .unwrap();
        let db = Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap());
        let ix = Index::new(
            db.clone(),
            db.clone(),
            Arc::new(kludge_kg::HashEmbedder),
            CoderIndexConfig::default(),
        );
        ix.index_repo(&r).unwrap();
        (Arc::new(ix), db, canonical_root(&r))
    }

    fn drive(lines: &[&str], deps: McpDeps) -> Vec<Value> {
        let input = lines.join("\n") + "\n";
        let mut out: Vec<u8> = Vec::new();
        serve(input.as_bytes(), &mut out, deps).unwrap();
        String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).expect("one JSON message per line"))
            .collect()
    }

    fn deps_over(ix: Option<Arc<Index>>, add: NoteAdder) -> McpDeps {
        McpDeps {
            open_index: Box::new(move || ix.ok_or_else(|| "no index in this test".to_string())),
            add_note: add,
            cwd: std::env::temp_dir(),
        }
    }

    fn no_notes() -> NoteAdder {
        Box::new(|_| Err("no notes in this test".into()))
    }

    #[test]
    fn initialize_and_tools_list() {
        let out = drive(
            &[
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#,
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                r#"{"jsonrpc":"2.0","id":"two","method":"initialize","params":{"protocolVersion":"1999-01-01"}}"#,
                r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
                r#"{"jsonrpc":"2.0","id":4,"method":"ping"}"#,
            ],
            // Never opened: neither initialize nor tools/list needs it.
            McpDeps {
                open_index: Box::new(|| panic!("the index opens lazily")),
                add_note: no_notes(),
                cwd: std::env::temp_dir(),
            },
        );
        assert_eq!(out.len(), 4, "the notification gets no reply: {out:?}");
        let init = &out[0]["result"];
        assert_eq!(out[0]["id"], 1);
        assert_eq!(init["protocolVersion"], "2025-03-26");
        assert_eq!(init["capabilities"], json!({ "tools": {} }));
        assert_eq!(init["serverInfo"]["name"], "kludge");
        assert_eq!(init["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(out[1]["id"], "two");
        assert_eq!(out[1]["result"]["protocolVersion"], LATEST);
        let tools = out[2]["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            [
                "search_code",
                "symbol",
                "neighbourhood",
                "why",
                "hub",
                "deps",
                "add_decision"
            ]
        );
        for t in tools {
            assert_eq!(t["inputSchema"]["type"], "object", "{t}");
            assert!(t["description"].as_str().is_some_and(|d| !d.is_empty()));
        }
        assert_eq!(out[3], json!({ "jsonrpc": "2.0", "id": 4, "result": {} }));
    }

    #[test]
    fn search_code_over_a_fixture_store() {
        let (ix, _db, root) = fixture("mcp-search");
        let name = root.file_name().unwrap().to_str().unwrap().to_string();
        let call = json!({
            "jsonrpc": "2.0", "id": 7, "method": "tools/call",
            "params": { "name": "search_code", "arguments": { "query": "load_user", "repo": name, "k": 3 } }
        })
        .to_string();
        let sym = json!({
            "jsonrpc": "2.0", "id": 8, "method": "tools/call",
            "params": { "name": "symbol", "arguments": { "name": "UserRepo.find" } }
        })
        .to_string();
        let missing = json!({
            "jsonrpc": "2.0", "id": 9, "method": "tools/call",
            "params": { "name": "search_code", "arguments": {} }
        })
        .to_string();
        let unknown = json!({
            "jsonrpc": "2.0", "id": 10, "method": "tools/call",
            "params": { "name": "nope", "arguments": {} }
        })
        .to_string();
        let out = drive(
            &[&call, &sym, &missing, &unknown],
            deps_over(Some(ix), no_notes()),
        );
        let r = &out[0]["result"];
        assert!(r.get("isError").is_none(), "{r}");
        let text = r["content"][0]["text"].as_str().unwrap();
        let first = text.lines().next().unwrap();
        assert!(
            first.contains(&format!("{name}/users.py:")) && first.ends_with("function load_user"),
            "{text}"
        );
        assert_eq!(r["content"][0]["type"], "text");
        let hits = r["structuredContent"]["hits"].as_array().unwrap();
        assert_eq!(hits[0]["symbol"], "load_user");
        assert!(hits[0]["fused"].as_f64().unwrap() > 1.0, "the named boost");
        let s = &out[1]["result"];
        assert_eq!(
            s["structuredContent"]["symbols"][0]["qualname"],
            "UserRepo.find"
        );
        assert!(
            s["content"][0]["text"]
                .as_str()
                .unwrap()
                .starts_with("method UserRepo.find")
        );
        assert_eq!(out[2]["result"]["isError"], true);
        assert!(
            out[2]["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("`query` is required")
        );
        assert_eq!(out[3]["error"]["code"], INVALID_PARAMS);
    }

    #[test]
    fn errors_keep_the_loop_alive() {
        let out = drive(
            &[
                r#"{"jsonrpc":"2.0","id":1,"method":"resources/list"}"#,
                r#"{"jsonrpc":"2.0","id":2,"method":"#,
                r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#,
                r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":1}}"#,
                r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"hub","arguments":{}}}"#,
            ],
            deps_over(None, no_notes()),
        );
        assert_eq!(out.len(), 4, "{out:?}");
        assert_eq!(out[0]["id"], 1);
        assert_eq!(out[0]["error"]["code"], METHOD_NOT_FOUND);
        assert_eq!(out[1]["id"], Value::Null);
        assert_eq!(out[1]["error"]["code"], PARSE_ERROR);
        assert_eq!(out[2]["result"], json!({}));
        // An index that cannot open: the reason, as a tool error.
        assert_eq!(out[3]["result"]["isError"], true);
        assert!(
            out[3]["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("no index in this test")
        );
    }

    /// `add_decision` with no server: the note is written to the store
    /// (the `kludge notes add` path).
    #[cfg(feature = "tab-notes")]
    #[test]
    fn add_decision_writes_a_note() {
        use kludge_storage::VectorStore;
        let dir = crate::search::test_dir("mcp-add");
        let db = Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap());
        let rt = tokio::runtime::Runtime::new().unwrap();
        let handle = rt.handle().clone();
        let store = db.clone();
        let add: NoteAdder = Box::new(move |draft| {
            let embed = Arc::new(kludge_agents::embeddings::EmbeddingClient::with_fake_model(
                std::time::Duration::ZERO,
                std::time::Duration::ZERO,
            ));
            crate::notes_cmd::add_with(
                store.clone(),
                store.clone(),
                embed,
                handle.clone(),
                &kludge_config::NotesConfig::default(),
                draft,
            )
        });
        let call = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "add_decision", "arguments": {
                "title": "Decision: retry a failed GET",
                "links": ["[[web:web/http.py#Client.get]]"],
                "tags": ["http"],
            } }
        })
        .to_string();
        let out = drive(&[&call], deps_over(None, add));
        let r = &out[0]["result"];
        assert!(r.get("isError").is_none(), "{r}");
        let id = r["structuredContent"]["id"].as_str().unwrap().to_string();
        assert!(
            r["content"][0]["text"]
                .as_str()
                .unwrap()
                .starts_with("added note Decision: retry a failed GET")
        );
        let rows = db.list(kludge_storage::NOTES_TABLE, 10).unwrap();
        let (_, p) = rows.iter().find(|(i, _)| *i == id).expect("the note");
        assert_eq!(p["title"], "Decision: retry a failed GET");
        let tags: Vec<&str> = p["tags"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(
            tags.contains(&"decision") && tags.contains(&"http"),
            "{tags:?}"
        );
        assert!(
            p["body_md"]
                .as_str()
                .unwrap()
                .contains("[[web:web/http.py#Client.get]]")
        );
        let links = kludge_tab_api::code_links::rows_from(
            kludge_storage::KvStore::iter(db.as_ref(), kludge_tab_api::code_links::TABLE, 0, 100)
                .unwrap(),
        );
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].symbol, "Client.get");
        // A missing title is the tool's error, not the protocol's.
        let bad = drive(
            &[
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"add_decision","arguments":{"links":[]}}}"#,
            ],
            deps_over(None, no_notes()),
        );
        assert_eq!(bad[0]["result"]["isError"], true);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
