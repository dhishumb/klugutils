//! Ermine example (Rust): a script that registers `:tab-sort` (reorder the window's tabs
//! by URL) and `:tab-count` (how many tabs per host) and serves them until the browser
//! goes away. Run it from `startup = ["~/path/ermine-example-tabs"]` or by hand.

use ermine_rpc::{Client, Message, Request, Response, RpcError};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn tabs(client: &mut Client) -> Result<Vec<Value>, ermine_rpc::ClientError> {
    Ok(client
        .call("tab.list", json!({}))?
        .as_array()
        .cloned()
        .unwrap_or_default())
}

fn tab_sort(client: &mut Client, window: u64) -> Result<String, String> {
    let mut list: Vec<Value> = tabs(client)
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|t| t["window"].as_u64() == Some(window))
        .collect();
    list.sort_by(|a, b| a["url"].as_str().cmp(&b["url"].as_str()));
    // Move each tab to its sorted position, in order: `tab-focus` by id is not a
    // command, so focus through RPC and move with `:tab-move`.
    for (pos, t) in list.iter().enumerate() {
        client
            .call("tab.focus", json!({"id": t["id"]}))
            .map_err(|e| e.to_string())?;
        client
            .call(
                "command.run",
                json!({"command": format!("tab-move {}", pos + 1)}),
            )
            .map_err(|e| e.to_string())?;
    }
    Ok(format!("sorted {} tabs by URL", list.len()))
}

fn tab_count(client: &mut Client) -> Result<String, String> {
    let mut hosts: BTreeMap<String, usize> = BTreeMap::new();
    for t in tabs(client).map_err(|e| e.to_string())? {
        let url = t["url"].as_str().unwrap_or("");
        let host = url
            .split("://")
            .nth(1)
            .unwrap_or(url)
            .split('/')
            .next()
            .unwrap_or("");
        *hosts.entry(host.to_string()).or_default() += 1;
    }
    let mut parts: Vec<String> = hosts.iter().map(|(h, n)| format!("{h}: {n}")).collect();
    parts.sort_by_key(|p| {
        std::cmp::Reverse(p.rsplit(' ').next().and_then(|n| n.parse::<usize>().ok()))
    });
    Ok(parts.join(", "))
}

fn main() {
    let mut client = match Client::connect() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ermine-example-tabs: cannot connect: {e} (is Ermine running?)");
            std::process::exit(2);
        }
    };
    for (name, desc) in [
        ("tab-sort", "Reorder this window's tabs by URL"),
        ("tab-count", "Show how many tabs are open per host"),
    ] {
        client
            .call("command.register", json!({"name": name, "desc": desc}))
            .expect("register");
    }
    // Serve invocations until the connection closes.
    loop {
        let msg = match client.next_message() {
            Ok(m) => m,
            Err(_) => break,
        };
        let Message::Request(Request {
            id: Some(id),
            method,
            params,
            ..
        }) = msg
        else {
            continue;
        };
        if method != "command.invoke" {
            continue;
        }
        let p = params.unwrap_or(Value::Null);
        let name = p["name"].as_str().unwrap_or("").to_string();
        let window = p["tab"]["window"].as_u64().unwrap_or(1);
        let outcome = match name.as_str() {
            "tab-sort" => tab_sort(&mut client, window),
            "tab-count" => tab_count(&mut client),
            other => Err(format!("{other}: no handler")),
        };
        let reply = match outcome {
            Ok(text) => Response::ok(id, json!({"messages": [{"level": "info", "text": text}]})),
            Err(e) => Response::err(id, RpcError::new(ermine_rpc::ERR_COMMAND, e)),
        };
        if client.send(&reply).is_err() {
            break;
        }
    }
}
