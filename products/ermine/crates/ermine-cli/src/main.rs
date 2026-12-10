//! `ermine-cli`: talk to a running Ermine over its RPC socket (see `ermine-rpc`).
//! Human-readable output by default, `--json` for the raw results.
//!
//! Each subcommand is a thin wrapper over one or two RPC methods (`docs/RPC.md`); the
//! subcommands, options and exit status are part of the 1.0 interface
//! (`docs/INTERFACES.md`). `cargo xtask bundle` copies the binary into the bundle next to
//! `ermine`. Tests drive a running browser with it (`docs/dev/TESTING.md`); the crate's
//! place in the workspace is in `docs/dev/ARCHITECTURE.md`.

use ermine_rpc::{Client, ClientError, Message};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::exit;
use std::time::Duration;

const VERSION: &str = env!("CARGO_PKG_VERSION");

const USAGE: &str = "\
usage: ermine-cli [-s SOCKET] [--json] <what> ...

  :COMMAND [ARGS...]         run a command line, e.g. ermine-cli :open -t https://example.com
  URL...                     open URLs the way a second `ermine URL` would
  tabs                       list the tabs (index, id, window, panes, url, title)
  current                    the current tab
  panes [INDEX|id:ID]        list a tab's panes (index, id, url, title; * focused)
  pane-open [URL] [-t TAB] [-m]
                             open a pane in the current tab (or TAB: INDEX|id:ID;
                             -m: as the master), at url.default_page without URL
  pane-close ID [-f]         close a pane (the last one closes its tab)
  pane-focus ID              focus a pane and its tab
  pane-move ID INDEX|id:ID|new
                             move a pane into another tab, or into a new one
  bookmarks [FOLDER]         list bookmarks (folder, url, title), or those in FOLDER
  open [URL] [-b] [--private]
                             open a tab (-b: in the background; --private: a private
                             tab, which needs no URL)
  close [INDEX|id:ID]        close the current tab (or the given one)
  focus INDEX|id:ID|name:LABEL
                             focus a tab (name: its name, exact or the one it
                             starts with or contains)
  eval JS                    evaluate JavaScript in the current pane, print the value
  text | html | selection    dump the current page
  get SETTING [URL]          print a setting (the value for URL with per-site overrides)
  set SETTING VALUE [-t]     set a setting (-t: temporarily)
  message TEXT [-e|-w]       show a statusbar message (error/warning)
  ask yesno|text TITLE       ask a question in the browser, print the answer
  events [TYPE...]           stream events as JSON lines until interrupted
  call METHOD [JSON]         raw JSON-RPC
  version                    browser and protocol versions
  socket                     print the socket path

  -s, --socket PATH          socket (default: $ERMINE_RPC_SOCKET or the one for $ERMINE_DIR)
  --json                     print raw JSON results
  --timeout SECS             wait at most SECS for an answer (0: no limit); default 20
                             for eval/text/html/selection, 60 for the rest, none for
                             ask, events and call
  -V, --version              print the client version

Exit status: 0 on success, 1 when the browser reported an error (a page that did not
answer in time included), 2 on usage or connection errors and when Ermine itself did not
answer in time.";

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut socket: Option<PathBuf> = None;
    let mut raw = false;
    let mut timeout: Option<u64> = None;
    while let Some(a) = args.first() {
        match a.as_str() {
            "--json" => {
                raw = true;
                args.remove(0);
            }
            "--timeout" => {
                args.remove(0);
                match args.first().map(|t| t.parse::<u64>()) {
                    Some(Ok(t)) => timeout = Some(t),
                    _ => usage_error("--timeout needs a number of seconds"),
                }
                args.remove(0);
            }
            "-s" | "--socket" => {
                args.remove(0);
                if args.is_empty() {
                    usage_error("-s needs a path");
                }
                socket = Some(PathBuf::from(args.remove(0)));
            }
            "-V" | "--version" => {
                println!("ermine-cli {VERSION}");
                return;
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return;
            }
            _ => break,
        }
    }
    let Some(what) = args.first().cloned() else {
        usage_error("nothing to do");
    };
    if what == "socket" {
        println!(
            "{}",
            socket.unwrap_or_else(ermine_rpc::socket_path).display()
        );
        return;
    }
    let path = socket.unwrap_or_else(ermine_rpc::socket_path);
    let mut client = match Client::connect_to(&path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ermine-cli: cannot connect to {}: {e}", path.display());
            eprintln!("ermine-cli: is Ermine running with this ERMINE_DIR?");
            exit(2);
        }
    };
    let wait = timeout.unwrap_or_else(|| default_timeout(&what));
    if wait > 0 {
        let _ = client.set_timeout(Some(Duration::from_secs(wait)));
    }
    let result = dispatch(&mut client, &what, &args[1..], raw, wait);
    match result {
        Ok(()) => {}
        Err(ClientError::Io(e))
            if matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) =>
        {
            eprintln!("ermine-cli: no answer from Ermine in {wait} s");
            eprintln!(
                "ermine-cli: if it stays like this, `ermine-cli :restart` reopens it with its tabs"
            );
            exit(2);
        }
        Err(ClientError::Rpc(e)) => {
            eprintln!("ermine-cli: {}", e.message);
            if let Some(data) = &e.data {
                for m in ermine_rpc::messages_of(data) {
                    if m.text != e.message {
                        eprintln!("  {}: {}", m.level, m.text);
                    }
                }
            }
            exit(1);
        }
        Err(e) => {
            eprintln!("ermine-cli: {e}");
            exit(2);
        }
    }
}

/// How long a request waits for its answer without `--timeout` (0: for ever): page reads
/// wait on the page (the browser gives up after 15 s and says why), the questions and the
/// event stream on a person or on events.
fn default_timeout(sub: &str) -> u64 {
    match sub {
        "eval" | "text" | "html" | "selection" => 20,
        "ask" | "events" | "call" => 0,
        _ => 60,
    }
}

/// The `timeout_ms` a page read asks the browser for: a second less than the client
/// waits, so the browser's error (which says why) arrives first.
fn page_timeout(wait: u64) -> Value {
    if wait == 0 {
        json!(600_000)
    } else {
        json!((wait * 1000).saturating_sub(1000).max(100))
    }
}

fn usage_error(msg: &str) -> ! {
    eprintln!("ermine-cli: {msg}\n\n{USAGE}");
    exit(2)
}

fn tab_param(spec: &str) -> Value {
    if let Some(id) = spec.strip_prefix("id:") {
        match id.parse::<i64>() {
            Ok(id) => json!({"id": id}),
            Err(_) => usage_error(&format!("bad tab id {id}")),
        }
    } else {
        match spec.parse::<i64>() {
            Ok(i) => json!({"index": i}),
            Err(_) => usage_error(&format!("bad tab index {spec}")),
        }
    }
}

/// `INDEX|id:ID` as the `tab`-taking params of `pane.*` (`{index}` or `{tab: id}`).
fn pane_tab_param(spec: &str) -> Value {
    match tab_param(spec) {
        Value::Object(mut m) => match m.remove("id") {
            Some(id) => json!({"tab": id}),
            None => Value::Object(m),
        },
        other => other,
    }
}

/// A pane id argument.
fn pane_id(what: &str, arg: Option<&String>) -> i64 {
    match arg.map(|a| a.strip_prefix("id:").unwrap_or(a).parse::<i64>()) {
        Some(Ok(id)) => id,
        Some(Err(_)) => usage_error(&format!("{what}: bad pane id {}", arg.unwrap())),
        None => usage_error(&format!("{what} needs a pane id (see `ermine-cli panes`)")),
    }
}

fn print(raw: bool, v: &Value) {
    if raw {
        println!("{}", serde_json::to_string(v).unwrap_or_default());
    } else {
        match v {
            Value::String(s) => println!("{s}"),
            Value::Null => {}
            other => println!(
                "{}",
                serde_json::to_string_pretty(other).unwrap_or_default()
            ),
        }
    }
}

fn print_messages(v: &Value) {
    for m in ermine_rpc::messages_of(v) {
        match m.level.as_str() {
            "info" => println!("{}", m.text),
            level => eprintln!("{level}: {}", m.text),
        }
    }
}

fn print_tab(t: &Value) {
    let s = |k: &str| t.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let n = |k: &str| t.get(k).and_then(|v| v.as_i64()).unwrap_or(0);
    let mark = if t.get("current").and_then(|v| v.as_bool()).unwrap_or(false) {
        "*"
    } else {
        " "
    };
    println!(
        "{mark}{:>3}  id:{:<4} w{}  {}p  {}  {}",
        n("index"),
        n("id"),
        n("window"),
        n("pane_count").max(1),
        s("url"),
        s("title")
    );
}

fn print_pane(i: usize, p: &Value) {
    let s = |k: &str| p.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let mark = if p.get("focused").and_then(|v| v.as_bool()).unwrap_or(false) {
        "*"
    } else {
        " "
    };
    println!(
        "{mark}{:>3}  pane:{:<4} {}  {}",
        i + 1,
        p.get("id").and_then(|v| v.as_i64()).unwrap_or(0),
        s("url"),
        s("title")
    );
}

fn dispatch(
    client: &mut Client,
    what: &str,
    rest: &[String],
    raw: bool,
    wait: u64,
) -> Result<(), ClientError> {
    match what {
        _ if what.starts_with(':') => {
            let mut parts = vec![what[1..].to_string()];
            parts.extend(rest.iter().cloned());
            let command = parts.join(" ");
            let v = client.call("command.run", json!({"command": command}))?;
            if raw {
                print(raw, &v);
            } else {
                print_messages(&v);
            }
        }
        "tabs" => {
            let v = client.call("tab.list", json!({}))?;
            if raw {
                print(raw, &v);
            } else if let Some(list) = v.as_array() {
                for t in list {
                    print_tab(t);
                }
            }
        }
        "panes" => {
            let params = rest.first().map_or(json!({}), |s| pane_tab_param(s));
            let v = client.call("pane.list", params)?;
            if raw {
                print(raw, &v);
            } else {
                for (i, p) in v.as_array().into_iter().flatten().enumerate() {
                    print_pane(i, p);
                }
            }
        }
        "pane-open" => {
            let mut params = json!({});
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "-t" => {
                        let Some(spec) = rest.get(i + 1) else {
                            usage_error("pane-open -t needs INDEX or id:ID");
                        };
                        if let Value::Object(m) = pane_tab_param(spec) {
                            params.as_object_mut().unwrap().extend(m);
                        }
                        i += 1;
                    }
                    "-m" => params["position"] = json!("master"),
                    url if !url.starts_with('-') => params["url"] = json!(url),
                    other => usage_error(&format!("pane-open: unknown option {other}")),
                }
                i += 1;
            }
            let v = client.call("pane.open", params)?;
            if raw {
                print(raw, &v);
            } else {
                println!(
                    "pane:{}  tab id:{}  {}",
                    v.get("id").and_then(|x| x.as_i64()).unwrap_or(0),
                    v.get("tab").and_then(|x| x.as_i64()).unwrap_or(0),
                    v.get("url").and_then(|x| x.as_str()).unwrap_or("")
                );
            }
        }
        "pane-close" => {
            let pane = pane_id("pane-close", rest.first());
            let force = rest.iter().any(|a| a == "-f");
            let v = client.call("pane.close", json!({"pane": pane, "force": force}))?;
            print(raw, &v);
        }
        "pane-focus" => {
            let pane = pane_id("pane-focus", rest.first());
            let v = client.call("pane.focus", json!({"pane": pane}))?;
            if raw {
                print(raw, &v);
            }
        }
        "pane-move" => {
            let pane = pane_id("pane-move", rest.first());
            let Some(target) = rest.get(1) else {
                usage_error("pane-move needs a target: INDEX, id:ID or new");
            };
            let mut params = if target == "new" {
                json!({"tab": "new"})
            } else {
                pane_tab_param(target)
            };
            params["pane"] = json!(pane);
            let v = client.call("pane.move", params)?;
            if raw {
                print(raw, &v);
            } else {
                print_tab(&v);
            }
        }
        "bookmarks" => {
            let params = rest.first().map_or(json!({}), |f| json!({"folder": f}));
            let v = client.call("bookmark.list", params)?;
            if raw {
                print(raw, &v);
            } else {
                for b in v.as_array().into_iter().flatten() {
                    let s = |k: &str| b.get(k).and_then(|v| v.as_str()).unwrap_or("");
                    println!("{}\t{}\t{}", s("folder"), s("url"), s("title"));
                }
            }
        }
        "current" => {
            let v = client.call("tab.current", json!({}))?;
            if raw {
                print(raw, &v);
            } else {
                print_tab(&v);
            }
        }
        "open" => {
            let url = rest.iter().find(|a| !a.starts_with('-'));
            let background = rest.iter().any(|a| a == "-b");
            let private = rest.iter().any(|a| a == "--private");
            if let Some(bad) = rest
                .iter()
                .find(|a| a.starts_with('-') && *a != "-b" && *a != "--private")
            {
                usage_error(&format!("open: unknown option {bad}"));
            }
            let mut params = json!({"background": background});
            if let Some(url) = url {
                params["url"] = json!(url);
            } else if !private {
                usage_error("open needs a URL");
            }
            // Only sent when asked for: an Ermine before 2.2 ignores it and would open an
            // ordinary tab (check `version`'s `features` for "private-tabs").
            if private {
                params["private"] = json!(true);
            }
            let v = client.call("tab.open", params)?;
            if raw {
                print(raw, &v);
            } else {
                print_tab(&v);
            }
        }
        "close" => {
            let params = rest.first().map(|s| tab_param(s)).unwrap_or(json!({}));
            let v = client.call("tab.close", params)?;
            print(raw, &v);
        }
        "focus" => {
            let Some(spec) = rest.first() else {
                usage_error("focus needs a tab index, id:ID or name:LABEL");
            };
            // `name:` only here: the other tab methods take no name.
            let params = match spec.strip_prefix("name:") {
                Some("") => usage_error("name: needs a tab name"),
                Some(name) => json!({"name": name}),
                None => tab_param(spec),
            };
            let v = client.call("tab.focus", params)?;
            if raw {
                print(raw, &v);
            }
        }
        "eval" => {
            let code = rest.join(" ");
            if code.is_empty() {
                usage_error("eval needs JavaScript");
            }
            let v = client.call(
                "js.eval",
                json!({"code": code, "timeout_ms": page_timeout(wait)}),
            )?;
            print(raw, &v);
        }
        "text" | "html" | "selection" => {
            let v = client.call(
                &format!("page.{what}"),
                json!({"timeout_ms": page_timeout(wait)}),
            )?;
            print(raw, &v);
        }
        "get" => {
            let Some(name) = rest.first() else {
                usage_error("get needs a setting name");
            };
            let mut params = json!({"name": name});
            if let Some(url) = rest.get(1) {
                params["url"] = json!(url);
            }
            let v = client.call("config.get", params)?;
            if raw {
                print(raw, &v);
            } else {
                println!("{name} = {}", v.get("value").unwrap_or(&Value::Null));
            }
        }
        "set" => {
            let (Some(name), Some(value)) = (rest.first(), rest.get(1)) else {
                usage_error("set needs a setting name and a value");
            };
            let temp = rest.iter().any(|a| a == "-t");
            let v = client.call(
                "config.set",
                json!({"name": name, "value": value, "temp": temp}),
            )?;
            if raw {
                print(raw, &v);
            } else {
                println!("{name} = {}", v.get("value").unwrap_or(&Value::Null));
            }
        }
        "message" => {
            let level = if rest.iter().any(|a| a == "-e") {
                "error"
            } else if rest.iter().any(|a| a == "-w") {
                "warning"
            } else {
                "info"
            };
            let text: Vec<&str> = rest
                .iter()
                .filter(|a| *a != "-e" && *a != "-w")
                .map(String::as_str)
                .collect();
            let v = client.call(
                "message.show",
                json!({"text": text.join(" "), "level": level}),
            )?;
            if raw {
                print(raw, &v);
            }
        }
        "ask" => {
            let (Some(kind), Some(title)) = (rest.first(), rest.get(1)) else {
                usage_error("ask needs a kind (yesno|text|alert) and a title");
            };
            let mut params = json!({"kind": kind, "title": title});
            if let Some(d) = rest.get(2) {
                params["default"] = json!(d);
            }
            let v = client.call("prompt.ask", params)?;
            print(raw, v.get("answer").unwrap_or(&Value::Null));
        }
        "events" => {
            let types: Vec<&str> = rest.iter().map(String::as_str).collect();
            client.call("events.subscribe", json!({"types": types}))?;
            loop {
                match client.next_message()? {
                    Message::Request(r) => {
                        if raw {
                            println!(
                                "{}",
                                serde_json::to_string(&r.params.unwrap_or(Value::Null))
                                    .unwrap_or_default()
                            );
                        } else {
                            let p = r.params.unwrap_or(Value::Null);
                            let t = p.get("type").and_then(|v| v.as_str()).unwrap_or(&r.method);
                            println!(
                                "{t} {}",
                                p.get("data")
                                    .map(|d| serde_json::to_string(d).unwrap_or_default())
                                    .unwrap_or_default()
                            );
                        }
                    }
                    Message::Response(_) => {}
                }
            }
        }
        "call" => {
            let Some(method) = rest.first() else {
                usage_error("call needs a method");
            };
            let params: Value = match rest.get(1) {
                Some(p) => serde_json::from_str(p)
                    .unwrap_or_else(|e| usage_error(&format!("bad JSON params: {e}"))),
                None => json!({}),
            };
            let v = client.call(method, params)?;
            print(true, &v);
        }
        "version" => {
            let v = client.call("version", json!({}))?;
            if raw {
                print(raw, &v);
            } else {
                println!(
                    "ermine {} (chromium {}, protocol {}); ermine-cli {VERSION}",
                    v.get("ermine").and_then(|x| x.as_str()).unwrap_or("?"),
                    v.get("chromium").and_then(|x| x.as_str()).unwrap_or("?"),
                    v.get("protocol").and_then(|x| x.as_i64()).unwrap_or(0)
                );
            }
        }
        _ => {
            // URLs (and `:commands` among them) open like a second `ermine` would.
            let mut all = vec![what.to_string()];
            all.extend(rest.iter().cloned());
            if all.iter().any(|a| a.starts_with('-')) {
                usage_error(&format!("unknown command {what}"));
            }
            let (commands, urls): (Vec<String>, Vec<String>) =
                all.into_iter().partition(|a| a.starts_with(':'));
            let cwd = std::env::current_dir()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            let v = client.call(
                "instance.open",
                json!({"urls": urls, "commands": commands, "cwd": cwd}),
            )?;
            if raw {
                print(raw, &v);
            } else {
                print_messages(&v);
            }
        }
    }
    Ok(())
}
