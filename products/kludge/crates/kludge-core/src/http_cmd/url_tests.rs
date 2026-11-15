//! `kludge http import <url>` (7.7) over the http verbs' fixture: a temp
//! store, a loopback FastAPI-like server (`/docs` + `/openapi.json`, a
//! 401 twin under `/locked`), stdin scripted (`Piped`).

use super::tests::Fixture;
use super::*;
use crate::stdin_query::tests::Piped;

fn args(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

const SPEC: &str = r#"{"openapi":"3.1.0","info":{"title":"Pets","version":"1"},"paths":{"/pets":{"get":{"tags":["pets"],"summary":"List pets"}},"/pets/{id}":{"get":{"tags":["pets"],"summary":"Get pet"}}}}"#;

/// A loopback server: `/docs` (Swagger UI naming `/openapi.json`), the
/// spec, and `/locked/...` answering 401 unless `Bearer tok-cli-1` came;
/// every request's authorization header recorded.
fn server() -> (String, Arc<std::sync::Mutex<Vec<Option<String>>>>) {
    use std::io::{BufRead, BufReader, Write};
    let seen: Arc<std::sync::Mutex<Vec<Option<String>>>> = Arc::default();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let s2 = seen.clone();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut c) = conn else { break };
            let mut r = BufReader::new(c.try_clone().unwrap());
            let mut line = String::new();
            let _ = r.read_line(&mut line);
            let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
            let mut auth = None;
            loop {
                let mut h = String::new();
                if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                    break;
                }
                if let Some((k, v)) = h.split_once(':')
                    && k.trim().eq_ignore_ascii_case("authorization")
                {
                    auth = Some(v.trim().to_string());
                }
            }
            s2.lock().unwrap().push(auth.clone());
            let (path, locked) = match path.strip_prefix("/locked") {
                Some(p) => (p.to_string(), true),
                None => (path, false),
            };
            let (status, ct, body) = if locked && auth.as_deref() != Some("Bearer tok-cli-1") {
                (
                    401,
                    "application/json",
                    r#"{"detail":"Not authenticated"}"#.to_string(),
                )
            } else {
                match path.as_str() {
                    "/docs" => (
                        200,
                        "text/html",
                        format!(
                            "<html><script>const ui = SwaggerUIBundle({{ url: '{}/openapi.json', dom_id: '#ui' }})</script></html>",
                            if locked { "/locked" } else { "" }
                        ),
                    ),
                    "/openapi.json" => (200, "application/json", SPEC.to_string()),
                    _ => (404, "text/plain", "nope".to_string()),
                }
            };
            let _ = write!(
                c,
                "HTTP/1.1 {status} X\r\ncontent-type: {ct}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (base, seen)
}

fn run(env: &CliEnv, line: &[&str], stdin: &mut Piped) -> Out {
    run_verb_in(env, &args(line), stdin)
}

#[test]
fn import_url_json_then_again_updates_and_paths_are_ls_paths() {
    let fx = Fixture::new();
    let env = fx.env();
    let (base, _) = server();
    let docs = format!("{base}/docs");
    let out = run(&env, &["import", &docs, "--json"], &mut Piped::new(""));
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let v = &out.value;
    let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    for k in [
        "collection",
        "source",
        "definition",
        "created",
        "requests",
        "added",
        "updated",
        "removed",
        "kept",
        "paths",
    ] {
        assert!(keys.contains(&k), "{k} in {keys:?}");
    }
    assert_eq!(keys.len(), 10, "{keys:?}");
    assert_eq!(v["collection"], "Pets");
    assert_eq!(v["source"], docs);
    assert_eq!(v["definition"], format!("{base}/openapi.json"));
    assert_eq!(v["created"], true);
    assert_eq!(
        (v["requests"].as_u64(), v["added"].as_u64()),
        (Some(2), Some(2))
    );
    let ls = run(&env, &["ls", "Pets", "--json"], &mut Piped::new(""));
    let ls_paths: Vec<serde_json::Value> = ls
        .value
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["path"].clone())
        .collect();
    assert_eq!(v["paths"].as_array().unwrap(), &ls_paths);
    // Again: the same collection, updated (nothing changed).
    let out = run(&env, &["import", &docs], &mut Piped::new(""));
    assert_eq!(out.code(), 0);
    assert_eq!(
        out.stdout,
        format!("imported Pets from {base}/openapi.json: 2 requests (+0 ~0 -0, 0 kept)\n")
    );
    assert_eq!(out.value["created"], false);
    let n = kludge_tab_http::import::collections_json(&*fx.kv)
        .unwrap()
        .iter()
        .filter(|(name, _)| name.starts_with("Pets"))
        .count();
    assert_eq!(n, 1);
}

#[test]
fn a_401_is_exit_3_and_the_token_comes_from_stdin_only() {
    let fx = Fixture::new();
    let env = fx.env();
    let (base, seen) = server();
    let docs = format!("{base}/locked/docs");
    let out = run(&env, &["import", &docs], &mut Piped::new(""));
    assert_eq!(out.code(), 3);
    assert_eq!(
        out.notes,
        [format!(
            "kludge: http import: {docs} answered 401 - retry with --preset <PREFIX> or --token -"
        )]
    );
    let out = run(
        &env,
        &["import", &docs, "--token", "-", "--json"],
        &mut Piped::new("tok-cli-1\nignored\n"),
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(
        out.value["definition"],
        format!("{base}/locked/openapi.json")
    );
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .any(|a| a.as_deref() == Some("Bearer tok-cli-1"))
    );
    // Never in the store.
    let rows = fx.kv.iter("http/collections", 0, usize::MAX).unwrap();
    assert!(
        rows.iter()
            .all(|(_, v)| !String::from_utf8_lossy(v).contains("tok-cli-1"))
    );
    // A token in argv, a terminal or an empty stdin: exit 2, nothing fetched.
    let n = seen.lock().unwrap().len();
    let out = run(
        &env,
        &["import", &docs, "--token", "tok-cli-1"],
        &mut Piped::new(""),
    );
    assert_eq!(out.code(), 2);
    assert!(out.notes[0].contains(TOKEN_TAKES_DASH), "{:?}", out.notes);
    let mut tty = Piped::new("tok-cli-1");
    tty.tty = true;
    let out = run(&env, &["import", &docs, "--token", "-"], &mut tty);
    assert_eq!(
        (out.code(), out.notes.clone()),
        (2, vec![TOKEN_STDIN_IS_TERMINAL.to_string()])
    );
    let out = run(
        &env,
        &["import", &docs, "--token", "-"],
        &mut Piped::new("\n"),
    );
    assert_eq!(
        (out.code(), out.notes.clone()),
        (2, vec![TOKEN_EMPTY.to_string()])
    );
    let out = run(
        &env,
        &["import", &docs, "--preset", "JWT", "--token", "-"],
        &mut Piped::new("x"),
    );
    assert_eq!(out.code(), 2);
    let out = run(&env, &["import", &docs, "--link"], &mut Piped::new(""));
    assert_eq!(out.code(), 2);
    assert_eq!(seen.lock().unwrap().len(), n);
    // Nothing there (a refused connection): exit 1, one line.
    let out = run(
        &env,
        &["import", "http://127.0.0.1:9/docs"],
        &mut Piped::new(""),
    );
    assert_eq!(out.code(), 1);
    assert!(
        out.notes[0].starts_with("kludge: http import: http://127.0.0.1:9/docs: "),
        "{:?}",
        out.notes
    );
}

#[test]
fn the_url_usage_parses() {
    let p = |v: &[&str]| parse_url_import(&args(v));
    assert_eq!(
        p(&[
            "https://h.test/docs",
            "--preset",
            "JWT",
            "--profile",
            "qa",
            "--json"
        ])
        .unwrap(),
        UrlCmd {
            url: "https://h.test/docs".into(),
            auth: UrlAuthArg::Preset("JWT".into()),
            json: true,
            profile: Some("qa".into()),
        }
    );
    assert_eq!(
        p(&["http://h", "--token", "-"]).unwrap().auth,
        UrlAuthArg::TokenStdin
    );
    assert!(p(&["http://h", "extra"]).is_err());
    assert!(p(&["http://h", "--nope"]).is_err());
    assert!(IMPORT_USAGE.contains(
        "kludge http import <url> [--preset <PREFIX> | --token -] [--profile <p>] [--json]"
    ));
}
