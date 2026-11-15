//! The Lambda client: JSON fixtures for every call (with paging), the
//! error lines, masking, the log tail's widening windows over the mock,
//! and the real client against a loopback fake (paths, markers, the
//! `lambda` / `logs` scopes, the double-encoded path of an ARN).

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use serde_json::json;

use super::*;
use crate::auth::{CredKind, Creds};
use crate::mock::{LAMBDA_FN, LAMBDA_QUIET_FN, LAMBDA_SECRET, MockLambda};

fn access(extra: &[(&str, &str)]) -> Access {
    let mut env = vec![("AWS_REGION".to_string(), "eu-west-1".to_string())];
    env.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    Access {
        env: CloudEnv::new("dev", env, vec![]),
        creds: Some(Creds {
            access_key_id: "AKIDEXAMPLE".into(),
            secret_access_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
            session_token: Some("tok".into()),
            region: "eu-west-1".into(),
            expires_at: None,
            kind: CredKind::Static,
            stored: false,
        }),
    }
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// Plan test: a fixture per call, the paging tokens read.
#[test]
fn fixtures_parse_with_paging() {
    let p = parse_functions(
        r#"{"Functions": [
            {"FunctionName": "a", "Runtime": "python3.12", "MemorySize": 256, "Timeout": 30,
             "LastModified": "2026-09-30T12:34:56.000+0000", "PackageType": "Zip"},
            {"FunctionName": "img", "MemorySize": 1024, "Timeout": 900, "PackageType": "Image",
             "LastModified": "2026-01-02T03:04:05.000+0000"}
        ], "NextMarker": "m2"}"#,
    )
    .unwrap();
    assert_eq!(p.next.as_deref(), Some("m2"));
    assert_eq!(p.functions.len(), 2);
    assert_eq!(
        p.functions[0].row(6),
        "a      python3.12  256MB   30s 2026-09-30"
    );
    assert_eq!(p.functions[1].runtime, "image");
    assert_eq!(
        parse_functions(r#"{"Functions": [], "NextMarker": null}"#)
            .unwrap()
            .next,
        None
    );
    assert_eq!(FunctionSummary::named("x").row(4), "x     (configured)");

    let f = parse_function(
        r#"{"Configuration": {"FunctionName": "a", "Environment": {"Variables": {"K": "v"}}},
            "Code": {"RepositoryType": "S3", "Location": "https://b.s3/x?X-Amz-Signature=s"},
            "Tags": {"team": "t"}, "Concurrency": {"ReservedConcurrentExecutions": 5}}"#,
    )
    .unwrap();
    assert_eq!(f.tags.len(), 1);
    assert_eq!(env_pairs(&f.config), vec![("K".into(), "v".into())]);
    assert_eq!(
        f.concurrency,
        Some(json!({"ReservedConcurrentExecutions": 5}))
    );
    assert!(parse_function(r#"{"Code": {}}"#).is_err());

    let v = parse_paged(
        r#"{"Versions": [{"Version": "$LATEST"}, {"Version": "1"}], "NextMarker": "v2"}"#,
        "Versions",
    )
    .unwrap();
    assert_eq!((v.items.len(), v.next.as_deref()), (2, Some("v2")));
    let a = parse_paged(
        r#"{"Aliases": [{"Name": "live", "FunctionVersion": "2"}]}"#,
        "Aliases",
    )
    .unwrap();
    assert_eq!((a.items.len(), a.next), (1, None));

    let p = parse_policy(
        r#"{"Policy": "{\"Version\":\"2012-10-17\",\"Statement\":[]}", "RevisionId": "r1"}"#,
    )
    .unwrap();
    assert_eq!(p["Policy"]["Version"], "2012-10-17");
    assert_eq!(p["RevisionId"], "r1");

    let l = parse_log_events(
        r#"{"events": [{"logStreamName": "s", "timestamp": 1700000000000, "message": "START\n",
            "ingestionTime": 1, "eventId": "e"}], "nextToken": "t2", "searchedLogStreams": []}"#,
    )
    .unwrap();
    assert_eq!(l.next.as_deref(), Some("t2"));
    assert_eq!(l.events[0].message, "START\n");
    let tail = LogTail {
        events: l.events,
        ..LogTail::default()
    };
    assert_eq!(tail.text(), "2023-11-14 22:13:20Z  START");
}

#[test]
fn errors_are_one_line_and_masking_hides_values() {
    let body =
        r#"{"Type": "User", "message": "User: x is not authorized to perform: lambda:GetPolicy"}"#;
    let code = error_code(Some("AccessDeniedException:http://internal"), body);
    assert_eq!(code.as_deref(), Some("AccessDeniedException"));
    let line = error_line(
        "lambda",
        403,
        "GetPolicy",
        code.as_deref(),
        body,
        Some("rid"),
    );
    assert_eq!(
        line,
        "lambda 403 GetPolicy: AccessDeniedException: User: x is not authorized to perform: lambda:GetPolicy (request id rid)"
    );
    assert!(scoped::is_access_denied(&line));
    let body = r#"{"__type": "ResourceNotFoundException", "message": "The specified log group does not exist."}"#;
    let line = error_line(
        "logs",
        400,
        "FilterLogEvents",
        error_code(None, body).as_deref(),
        body,
        None,
    );
    assert_eq!(
        line,
        "logs 400 FilterLogEvents: ResourceNotFoundException: The specified log group does not exist."
    );
    assert!(is_not_found(&line));

    let c = json!({"FunctionName": "a", "Environment": {"Variables": {"PW": LAMBDA_SECRET}}});
    let m = mask_config(&c);
    assert_eq!(m["Environment"]["Variables"]["PW"], MASK);
    assert!(!m.to_string().contains(LAMBDA_SECRET));
    let code = mask_code(&json!({"Location": "https://b/x?X-Amz-Security-Token=tok&s=1"}));
    assert_eq!(code["Location"], "https://b/x?(presigned query hidden)");
    assert_eq!(
        env_error(
            &json!({"Environment": {"Error": {"ErrorCode": "KMSAccessDenied", "Message": "no"}}})
        ),
        Some("KMSAccessDenied: no".into())
    );
    assert_eq!(
        short_name("arn:aws:lambda:us-east-1:111111111111:function:orders:live"),
        "orders"
    );
    assert_eq!(log_group("arn:aws:lambda:r:a:function:f"), "/aws/lambda/f");
    let env = CloudEnv::new(
        "p",
        vec![("LAMBDA_FUNCTIONS".into(), "a, b\nb ,c".into())],
        vec![],
    );
    assert_eq!(
        configured_functions(&env),
        Some(vec!["a".into(), "b".into(), "c".into()])
    );
    for k in PROFILE_KEYS {
        assert!(crate::auth::PROFILE_KEYS.contains(&k), "{k}");
    }
}

/// The tail: 300 lines in the last four minutes fill 200 from the first
/// window, oldest dropped; 50 two-hour-old lines widen to the day; no
/// log group is the call's error; pages are followed (and capped).
#[test]
fn the_log_tail_widens_its_window_and_keeps_the_newest() {
    let m = MockLambda::sample();
    let a = access(&[]);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let t = rt()
        .block_on(recent_logs(&m, &a, LAMBDA_FN, 200, now))
        .unwrap();
    assert_eq!(t.events.len(), 200);
    assert_eq!(t.window, LOG_WINDOWS[0]);
    assert!(
        t.events[0].message.contains("request 100"),
        "{:?}",
        t.events[0]
    );
    assert!(t.events[199].message.contains("request 299"));
    assert_eq!(t.calls, 1);

    let t = rt()
        .block_on(recent_logs(&m, &a, LAMBDA_QUIET_FN, 200, now))
        .unwrap();
    assert_eq!(t.events.len(), 50);
    assert_eq!(t.window, LOG_WINDOWS[3], "the widest window holds them all");
    assert_eq!(window_text(t.window), "7d");
    assert_eq!(t.calls, 4, "one call per window");

    let e = rt()
        .block_on(recent_logs(&m, &a, "thumbnailer", 200, now))
        .unwrap_err();
    assert!(is_not_found(&e), "{e}");

    // Pages of 7: followed until the tail is whole, then capped.
    let paged = MockLambda {
        log_page: 7,
        ..MockLambda::sample()
    };
    let t = rt()
        .block_on(recent_logs(&paged, &a, LAMBDA_FN, 20, now))
        .unwrap();
    assert!(t.truncated, "300 lines in pages of 7 pass the page cap");
    assert_eq!(t.calls, LOG_PAGES);
    let t = rt()
        .block_on(recent_logs(&paged, &a, LAMBDA_QUIET_FN, 20, now))
        .unwrap();
    assert_eq!(t.events.len(), 20);
    assert!(t.events[19].message.contains("line 49"));
    assert!(!t.truncated);
}

/// The fake Lambda + Logs on loopback: `answer(method, target, body)` ->
/// `(status, headers, body)`; every request line logged with its scope.
struct Fake {
    endpoint: String,
    log: Arc<Mutex<Vec<String>>>,
}

type Answer = (u16, &'static str, String);

fn fake(answer: impl Fn(&str, &str, &str) -> Answer + Send + 'static) -> Fake {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", l.local_addr().unwrap());
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { break };
            let mut buf = Vec::new();
            let mut b = [0u8; 8192];
            let head_end = loop {
                if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break i + 4;
                }
                match s.read(&mut b) {
                    Ok(0) | Err(_) => break buf.len(),
                    Ok(n) => buf.extend_from_slice(&b[..n]),
                }
            };
            let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
            let len: usize = head
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse().ok())?
                })
                .unwrap_or(0);
            while buf.len() < head_end + len {
                match s.read(&mut b) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buf.extend_from_slice(&b[..n]),
                }
            }
            let body = String::from_utf8_lossy(&buf[head_end..]).into_owned();
            let line = head.lines().next().unwrap_or("").to_string();
            let mut parts = line.split(' ');
            let method = parts.next().unwrap_or("").to_string();
            let target = parts.next().unwrap_or("").to_string();
            let lower = head.to_ascii_lowercase();
            let scope = if lower.contains("/lambda/aws4_request") {
                "lambda"
            } else if lower.contains("/logs/aws4_request") {
                "logs"
            } else {
                "?"
            };
            let op = lower
                .lines()
                .find_map(|l| l.strip_prefix("x-amz-target: "))
                .map(|t| format!(" {t}"))
                .unwrap_or_default();
            seen.lock()
                .unwrap()
                .push(format!("{scope} {method} {target}{op}"));
            let (status, headers, out) = answer(&method, &target, &body);
            let _ = write!(
                s,
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n{headers}x-amzn-requestid: fake-1\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{out}",
                out.len()
            );
        }
    });
    Fake { endpoint, log }
}

/// The real client over the fake: `ListFunctions` pages by `Marker`,
/// `GetFunction` / versions / aliases / policy paths (an ARN's colons
/// encoded), a missing policy is `None`, a refusal is one line with its
/// code, logs signed for `logs` with the target and paged by
/// `nextToken`.
#[test]
fn the_real_client_against_a_fake_pages_and_scopes() {
    let f = fake(|method, target, body| {
        let ok = |s: String| (200, "", s);
        match (method, target) {
            ("GET", t) if t.starts_with("/2015-03-31/functions/?") && !t.contains("Marker=") => ok(
                json!({"Functions": [{"FunctionName": "a", "Runtime": "python3.12"}], "NextMarker": "m2"}).to_string(),
            ),
            ("GET", t) if t.starts_with("/2015-03-31/functions/?") => ok(
                json!({"Functions": [{"FunctionName": "b", "Runtime": "java21"}]}).to_string(),
            ),
            ("GET", "/2015-03-31/functions/a") => ok(json!({
                "Configuration": {"FunctionName": "a", "Environment": {"Variables": {"PW": "x"}}},
                "Code": {"Location": "https://s3/x?sig=1"},
                "Tags": {"k": "v"}
            })
            .to_string()),
            ("GET", t) if t.starts_with("/2015-03-31/functions/arn%3Aaws%3Alambda%3Aeu-west-1%3A111111111111%3Afunction%3Aa/versions") => ok(
                json!({"Versions": [{"Version": "1"}]}).to_string(),
            ),
            ("GET", t) if t.starts_with("/2015-03-31/functions/a/aliases") => ok(
                json!({"Aliases": []}).to_string(),
            ),
            ("GET", "/2015-03-31/functions/a/policy") => (
                404,
                "x-amzn-errortype: ResourceNotFoundException:\r\n",
                json!({"Type": "User", "Message": "No policy is associated with the given resource."}).to_string(),
            ),
            ("GET", "/2015-03-31/functions/b/policy") => (
                403,
                "x-amzn-errortype: AccessDeniedException:\r\n",
                json!({"Message": "not authorized"}).to_string(),
            ),
            ("POST", "/") if body.contains("nextToken") => ok(
                json!({"events": [{"timestamp": 2, "message": "two", "logStreamName": "s"}]}).to_string(),
            ),
            ("POST", "/") => ok(json!({
                "events": [{"timestamp": 1, "message": "one", "logStreamName": "s"}],
                "nextToken": "n2"
            })
            .to_string()),
            _ => (500, "", "{}".into()),
        }
    });
    let a = access(&[
        ("LAMBDA_ENDPOINT", &f.endpoint),
        ("LOGS_ENDPOINT", &f.endpoint),
    ]);
    let api = RealLambda;
    let runtime = rt();
    let list = runtime.block_on(list_all(&api, &a)).unwrap();
    assert_eq!(
        list.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(),
        ["a", "b"]
    );
    let info = runtime.block_on(api.get_function(&a, "a")).unwrap();
    assert_eq!(info.tags.len(), 1);
    let arn = "arn:aws:lambda:eu-west-1:111111111111:function:a";
    let v = runtime.block_on(all_pages(&api, &a, arn, true)).unwrap();
    assert_eq!(v.len(), 1);
    assert!(
        runtime
            .block_on(all_pages(&api, &a, "a", false))
            .unwrap()
            .is_empty()
    );
    assert_eq!(runtime.block_on(api.get_policy(&a, "a")).unwrap(), None);
    let e = runtime.block_on(api.get_policy(&a, "b")).unwrap_err();
    assert_eq!(
        e,
        "lambda 403 GetPolicy: AccessDeniedException: not authorized (request id fake-1)"
    );
    let now = 10 * 86_400_000;
    let t = runtime
        .block_on(recent_logs(&api, &a, "a", 5, now))
        .unwrap();
    assert_eq!(
        t.events
            .iter()
            .map(|e| e.message.as_str())
            .collect::<Vec<_>>(),
        ["one", "two"],
        "each window read through its two pages; under 5 lines, the widest"
    );
    assert_eq!((t.window, t.calls), (LOG_WINDOWS[3], 8));
    let log = f.log.lock().unwrap().clone();
    assert_eq!(log[0], "lambda GET /2015-03-31/functions/?MaxItems=50");
    assert_eq!(
        log[1],
        "lambda GET /2015-03-31/functions/?Marker=m2&MaxItems=50"
    );
    assert_eq!(log[2], "lambda GET /2015-03-31/functions/a");
    assert!(
        log[3].starts_with(
            "lambda GET /2015-03-31/functions/arn%3Aaws%3Alambda%3Aeu-west-1%3A111111111111%3Afunction%3Aa/versions?MaxItems=50"
        ),
        "{}",
        log[3]
    );
    assert!(
        log.iter()
            .any(|l| l == "logs POST / logs_20140328.filterlogevents"),
        "{log:?}"
    );
}

/// The ARN path signs encoded twice (`%3A` -> `%253A`), the wire once.
#[test]
fn an_arn_path_signs_double_encoded() {
    let a = access(&[]);
    let r = lambda_request(
        &a,
        "GET",
        &function_path("arn:aws:lambda:eu-west-1:1:function:f", ""),
        Vec::new(),
    )
    .unwrap();
    assert_eq!(
        r.url(),
        "https://lambda.eu-west-1.amazonaws.com/2015-03-31/functions/arn%3Aaws%3Alambda%3Aeu-west-1%3A1%3Afunction%3Af"
    );
    assert_eq!(
        r.double_encoded_path(),
        "/2015-03-31/functions/arn%253Aaws%253Alambda%253Aeu-west-1%253A1%253Afunction%253Af"
    );
    let creds = a.creds().unwrap();
    let t = std::time::SystemTime::UNIX_EPOCH;
    let once = r.signed_headers(creds, "eu-west-1", t);
    let twice = r.signed_headers_for(&r.double_encoded_path(), creds, "eu-west-1", t);
    let auth = |h: &[(String, String)]| {
        h.iter()
            .find(|(k, _)| k == "authorization")
            .map(|(_, v)| v.clone())
            .unwrap()
    };
    assert_ne!(auth(&once), auth(&twice));
    assert!(auth(&twice).contains("/eu-west-1/lambda/aws4_request"));
    // The region override reaches both hosts.
    let a = access(&[("AWS_LAMBDA_REGION", "ap-south-1")]);
    assert_eq!(
        lambda_request(&a, "GET", "functions/", vec![])
            .unwrap()
            .host,
        "lambda.ap-south-1.amazonaws.com"
    );
    assert_eq!(
        logs_request(&a, "FilterLogEvents", &json!({}))
            .unwrap()
            .host,
        "logs.ap-south-1.amazonaws.com"
    );
}
