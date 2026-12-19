//! A short reading of a request body, for rows that all read the same
//! method and path (every flow `POST /invocations`, `POST /graphql`,
//! `POST /mcp`): the Traffic table's "Summary" column, its search and
//! its sort ([`crate::Flow::body_summary`]).
//!
//! In order, the first that applies:
//!
//! 1. gRPC: the method (`Reserve`).
//! 2. JSON-RPC (`jsonrpc`, or `method` with `params`/`id`): the method,
//!    with the tool or prompt name for MCP's `tools/call` and
//!    `prompts/get` (`tools/call get_weather`); a batch lists its methods.
//! 3. GraphQL (`query` holding a GraphQL document): the operation type and
//!    name (`mutation CreateUser`; `query user` for an anonymous one).
//! 4. A top-level key that names what is asked for: `action`,
//!    `operation`, `op`, `command`, `method`, `event`, `type`, `intent`,
//!    `task`, `tool`, `function`, `name`, `kind` (`action=deploy`); also in
//!    form bodies (`Action=Publish`).
//! 5. A model call: `model=gpt-4o messages=3`.
//! 6. A text the request is about: `utterance`, `prompt`, `question`,
//!    `query`, `message`, `text`, `input`, `q`, `content`
//!    (`utterance="what is 2 + 3"`).
//! 7. Otherwise the first top-level fields, compact
//!    (`input={x=2 y=3} context=false`).
//!
//! Cheap and safe: only the body preview earwig already keeps (redacted
//! unless the session reveals secrets) is read, one JSON parse of at most
//! [`MAX_PARSE`] bytes; keys that look like credentials
//! ([`crate::redact::is_sensitive_key`]), redacted values, URLs with a
//! user or password, and secret query parameters are never shown, also
//! when the session reveals secrets. At most [`MAX_CHARS`] characters.

use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::Value;

use crate::model::{Flow, FlowKind};
use crate::redact::{is_sensitive_key, redact_target};

/// Bodies longer than this are not parsed (previews are 16 KiB).
pub const MAX_PARSE: usize = 64 * 1024;
/// A summary is cut to this many characters.
pub const MAX_CHARS: usize = 72;
/// A quoted text is cut to this many characters.
const MAX_TEXT: usize = 48;

/// The summary of a flow's request (see the module docs), or `None`.
pub fn body_summary(f: &Flow) -> Option<String> {
    if f.kind == FlowKind::Grpc
        && let Some(c) = &f.grpc
        && !c.method.is_empty()
    {
        return Some(cut(&c.method, MAX_CHARS));
    }
    if !f.kind.is_http() {
        return None;
    }
    let req = f.http.as_ref()?;
    let body = req.body_preview.as_deref()?;
    summarize_body(body)
}

/// The summary of a body's text: JSON (object or batch) or a form.
pub fn summarize_body(body: &str) -> Option<String> {
    let t = body.trim();
    if t.is_empty() || t.len() > MAX_PARSE {
        return None;
    }
    let s = match t.as_bytes()[0] {
        b'{' => serde_json::from_str::<Ordered>(t)
            .ok()
            .and_then(|o| object(&o.0)),
        b'[' => serde_json::from_str::<Vec<Value>>(t)
            .ok()
            .and_then(|v| batch(&v)),
        _ => form(t),
    }?;
    let s = s.trim().to_string();
    (!s.is_empty()).then(|| cut(&s, MAX_CHARS))
}

/// A JSON object's members in document order (serde_json's map sorts).
struct Ordered(Vec<(String, Value)>);

impl<'de> Deserialize<'de> for Ordered {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Ordered;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Ordered, A::Error> {
                let mut out = Vec::new();
                while let Some((k, v)) = m.next_entry::<String, Value>()? {
                    out.push((k, v));
                }
                Ok(Ordered(out))
            }
        }
        d.deserialize_map(V)
    }
}

/// `s` cut to `max` characters, with `…` when cut.
fn cut(s: &str, max: usize) -> String {
    let s = s.replace(['\r', '\n', '\t'], " ");
    if s.chars().count() <= max {
        return s;
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// A key without case, `_` and `-`: `operation_name` = `operationName`.
fn flat(k: &str) -> String {
    k.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// A string value fit to show: not a redaction placeholder, not a URL
/// with a user or password, secret query parameters redacted.
fn safe_text(v: &str) -> Option<String> {
    if v.contains("[redacted") {
        return None;
    }
    if let Some((_, rest)) = v.split_once("://") {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if authority.contains('@') {
            return None;
        }
    }
    Some(redact_target(v).unwrap_or_else(|| v.to_string()))
}

/// A scalar shown as is: a short single-line string, a number, a bool.
fn scalar(key: &str, v: &Value, max: usize) -> Option<String> {
    if is_sensitive_key(key) {
        return None;
    }
    match v {
        Value::String(s) if !s.trim().is_empty() && !s.contains('\n') && s.len() <= 200 => {
            safe_text(s.trim()).map(|s| cut(&s, max))
        }
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// `"text with spaces"` quoted, a plain word as is.
fn quoted(s: &str) -> String {
    if s.is_empty() || s.contains([' ', '=', '"', '{', '}']) {
        format!("\"{}\"", s.replace('"', "'"))
    } else {
        s.to_string()
    }
}

/// Keys that name what a request asks for, most telling first.
const NAME_KEYS: &[&str] = &[
    "action",
    "operation",
    "operationname",
    "op",
    "command",
    "cmd",
    "method",
    "event",
    "eventtype",
    "detailtype",
    "type",
    "intent",
    "task",
    "tool",
    "toolname",
    "function",
    "functionname",
    "name",
    "kind",
];

/// Keys holding the text a request is about.
const TEXT_KEYS: &[&str] = &[
    "utterance",
    "prompt",
    "question",
    "query",
    "message",
    "text",
    "input",
    "q",
    "content",
];

fn get<'a>(o: &'a [(String, Value)], key: &str) -> Option<&'a Value> {
    o.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn object(o: &[(String, Value)]) -> Option<String> {
    if let Some(s) = json_rpc(o) {
        return Some(s);
    }
    if let Some(s) = graphql(o) {
        return Some(s);
    }
    for want in NAME_KEYS {
        if let Some((k, v)) = o.iter().find(|(k, _)| flat(k) == *want)
            && let Some(s) = scalar(k, v, MAX_CHARS)
        {
            return Some(format!("{k}={}", quoted(&s)));
        }
    }
    if let Some(Value::String(m)) = get(o, "model")
        && let Some(m) = safe_text(m)
    {
        let mut s = format!("model={}", quoted(&cut(&m, 40)));
        if let Some(Value::Array(msgs)) = get(o, "messages") {
            s.push_str(&format!(" messages={}", msgs.len()));
        }
        return Some(s);
    }
    for want in TEXT_KEYS {
        if let Some((k, v)) = o.iter().find(|(k, _)| flat(k) == *want)
            && let Value::String(_) = v
            && let Some(s) = scalar(k, v, MAX_TEXT)
        {
            return Some(format!("{k}=\"{}\"", s.replace('"', "'")));
        }
    }
    compact(o)
}

/// JSON-RPC 2.0 (and MCP on top of it): the method.
fn json_rpc(o: &[(String, Value)]) -> Option<String> {
    let Some(Value::String(method)) = get(o, "method") else {
        return None;
    };
    let rpc = get(o, "jsonrpc").is_some() || get(o, "params").is_some() || get(o, "id").is_some();
    if !rpc || method.is_empty() || method.len() > 120 {
        return None;
    }
    let mut s = safe_text(method)?;
    // MCP: which tool, prompt or resource.
    if let Some(Value::Object(p)) = get(o, "params") {
        let what = match method.as_str() {
            "tools/call" | "prompts/get" => p.get("name"),
            "resources/read" | "resources/subscribe" => p.get("uri"),
            _ => None,
        };
        if let Some(Value::String(n)) = what
            && let Some(n) = safe_text(n)
        {
            s.push(' ');
            s.push_str(&n);
        }
    }
    Some(s)
}

/// GraphQL over HTTP: `{"query": "mutation CreateUser(...) {...}", "operationName": ...}`.
fn graphql(o: &[(String, Value)]) -> Option<String> {
    let Some(Value::String(q)) = get(o, "query") else {
        return None;
    };
    let doc = q.trim_start();
    let (kind, rest) = ["query", "mutation", "subscription"]
        .iter()
        .find_map(|k| doc.strip_prefix(k).map(|r| (*k, r)))
        .or_else(|| doc.starts_with('{').then_some(("query", doc)))?;
    // `queryFoo` is not the keyword.
    if rest
        .chars()
        .next()
        .is_some_and(|c| c.is_alphanumeric() || c == '_')
    {
        return None;
    }
    let ident = |s: &str| -> Option<String> {
        let id: String = s
            .trim_start()
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        (!id.is_empty()).then_some(id)
    };
    if let Some(Value::String(n)) = get(o, "operationName")
        && !n.is_empty()
    {
        return Some(format!("{kind} {}", cut(n, 60)));
    }
    if let Some(name) = ident(rest) {
        return Some(format!("{kind} {name}"));
    }
    // Anonymous: the first field selected.
    let body = rest.split_once('{').map(|(_, b)| b).unwrap_or("");
    Some(match ident(body) {
        Some(field) => format!("{kind} {field}"),
        None => kind.to_string(),
    })
}

/// A JSON array: a JSON-RPC or GraphQL batch.
fn batch(v: &[Value]) -> Option<String> {
    let names: Vec<String> = v
        .iter()
        .filter_map(|x| match x {
            Value::Object(m) => {
                let o: Vec<(String, Value)> =
                    m.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                json_rpc(&o).or_else(|| graphql(&o))
            }
            _ => None,
        })
        .collect();
    if names.is_empty() {
        return None;
    }
    Some(format!("batch of {}: {}", v.len(), names.join(", ")))
}

/// A form body (`Action=Publish&Version=...`): the name-like field.
fn form(t: &str) -> Option<String> {
    if t.contains(char::is_whitespace) || !t.contains('=') {
        return None;
    }
    let pairs: Vec<(&str, &str)> = t.split('&').filter_map(|p| p.split_once('=')).collect();
    for want in NAME_KEYS {
        if let Some((k, v)) = pairs.iter().find(|(k, _)| flat(k) == *want)
            && !v.is_empty()
            && !is_sensitive_key(k)
            && v.len() <= 120
        {
            return Some(format!("{k}={}", safe_text(v)?));
        }
    }
    None
}

/// The first top-level fields, logfmt-like: `input={x=2 y=3} context=false`.
fn compact(o: &[(String, Value)]) -> Option<String> {
    let mut parts = Vec::new();
    let mut len = 0;
    for (k, v) in o {
        if is_sensitive_key(k) {
            continue;
        }
        let shown = match v {
            Value::Object(m) => {
                let inner: Vec<String> = m
                    .iter()
                    .filter(|(k, _)| !is_sensitive_key(k))
                    .take(3)
                    .filter_map(|(k, v)| match v {
                        Value::Object(_) => Some(format!("{k}={{…}}")),
                        Value::Array(a) => Some(format!("{k}=[{}]", a.len())),
                        _ => scalar(k, v, 24).map(|s| format!("{k}={}", quoted(&s))),
                    })
                    .collect();
                let more = if m.len() > 3 { " …" } else { "" };
                format!("{{{}{more}}}", inner.join(" "))
            }
            Value::Array(a) => format!("[{}]", a.len()),
            Value::Null => continue,
            _ => match scalar(k, v, 32) {
                Some(s) => quoted(&s),
                None => continue,
            },
        };
        let part = format!("{k}={shown}");
        len += part.chars().count() + 1;
        parts.push(part);
        if parts.len() >= 3 || len >= MAX_CHARS {
            break;
        }
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{GrpcCall, HttpMessage};

    fn s(body: &str) -> Option<String> {
        summarize_body(body)
    }

    #[test]
    fn json_rpc_and_mcp() {
        assert_eq!(
            s(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#).as_deref(),
            Some("initialize")
        );
        assert_eq!(
            s(r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"get_weather","arguments":{"city":"Oslo"}}}"#)
                .as_deref(),
            Some("tools/call get_weather")
        );
        assert_eq!(
            s(r#"[{"jsonrpc":"2.0","method":"a","id":1},{"jsonrpc":"2.0","method":"b","id":2}]"#)
                .as_deref(),
            Some("batch of 2: a, b")
        );
        // A response carries no method: the generic reading.
        assert_eq!(
            s(r#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#).as_deref(),
            Some("jsonrpc=2.0 id=1 result={ok=true}")
        );
    }

    #[test]
    fn graphql_operations() {
        assert_eq!(
            s(r#"{"query":"mutation CreateUser($n: String!) { createUser(name: $n) { id } }","variables":{"n":"x"}}"#)
                .as_deref(),
            Some("mutation CreateUser")
        );
        assert_eq!(
            s(r#"{"query":"query { viewer { login } }"}"#).as_deref(),
            Some("query viewer")
        );
        assert_eq!(
            s(r#"{"query":"{ user(id: 4) { name } }"}"#).as_deref(),
            Some("query user")
        );
        assert_eq!(
            s(r#"{"operationName":"Feed","query":"query Feed { feed { id } }"}"#).as_deref(),
            Some("query Feed")
        );
        // Not GraphQL: a search text called `query`.
        assert_eq!(
            s(r#"{"query":"queryless cats"}"#).as_deref(),
            Some("query=\"queryless cats\"")
        );
    }

    #[test]
    fn name_like_keys_text_and_models() {
        assert_eq!(
            s(r#"{"payload":{"a":1},"action":"deploy"}"#).as_deref(),
            Some("action=deploy")
        );
        assert_eq!(
            s(r#"{"Type":"OrderPlaced","id":3}"#).as_deref(),
            Some("Type=OrderPlaced")
        );
        assert_eq!(
            s(r#"{"model":"gpt-4o","messages":[{},{},{}],"stream":true}"#).as_deref(),
            Some("model=gpt-4o messages=3")
        );
        assert_eq!(
            s(r#"{"utterance":"what is 2 + 3","context":true}"#).as_deref(),
            Some("utterance=\"what is 2 + 3\"")
        );
        assert_eq!(
            s("Action=Publish&TopicArn=arn%3Aaws&Version=2010-03-31").as_deref(),
            Some("Action=Publish")
        );
        assert!(s("plain text body").is_none());
        assert!(s(r#"{"broken": "#).is_none());
        assert!(s("").is_none());
    }

    #[test]
    fn the_real_flowsmith_invocations_read_apart() {
        // Bodies seen on podman's gvproxy (every row `POST /invocations`).
        let rows = [
            r#"{"input":{"x":2,"y":3},"context":false}"#,
            r#"{"input":{"x":"two"},"context":false}"#,
            r#"{"utterance":"what is 2 + 3","context":true}"#,
            r#"{"requestId":"fsreq-earwig-async-1797657815","utterance":"a sentence about otters, please","input":{"topic":"otters"},"context":true}"#,
            r#"{"requestId":"fsreq-earwig-async-1797657815","context":true}"#,
        ];
        let got: Vec<String> = rows.iter().map(|b| s(b).unwrap()).collect();
        assert_eq!(
            got,
            [
                "input={x=2 y=3} context=false",
                "input={x=two} context=false",
                "utterance=\"what is 2 + 3\"",
                "utterance=\"a sentence about otters, please\"",
                "requestId=fsreq-earwig-async-1797657815 context=true",
            ]
        );
    }

    #[test]
    fn credentials_never_show() {
        // Sensitive keys are skipped, also when the body was not redacted
        // (a session that reveals secrets).
        assert_eq!(
            s(r#"{"password":"hunter2","token":"abc","user":"sam"}"#).as_deref(),
            Some("user=sam")
        );
        assert_eq!(
            s(r#"{"name":"[redacted, 12 chars]","id":4}"#).as_deref(),
            Some("id=4")
        );
        let url = s(r#"{"action":"https://u:p@db.local/x"}"#);
        assert!(url.as_ref().is_none_or(|u| !u.contains("u:p")), "{url:?}");
        assert_eq!(
            s(r#"{"action":"/hook?token=s3cret&x=1"}"#).as_deref(),
            Some("action=\"/hook?token=[redacted, 6 chars]&x=1\"")
        );
        assert_eq!(
            s("password=hunter2&Action=Login").as_deref(),
            Some("Action=Login")
        );
        assert_eq!(s(r#"{"apiKey":"k","secret":"v"}"#), None);
    }

    #[test]
    fn long_values_are_cut_and_flows_use_the_request() {
        let long = format!(r#"{{"action":"{}"}}"#, "a".repeat(300));
        assert!(s(&long).is_none(), "over 200 chars is not a name");
        let long = format!(r#"{{"prompt":"{}"}}"#, "word ".repeat(30));
        let got = s(&long).unwrap();
        assert!(
            got.chars().count() <= MAX_TEXT + 10 && got.contains('…'),
            "{got}"
        );

        let mut f = Flow {
            kind: FlowKind::Http,
            http: Some(HttpMessage {
                is_request: true,
                method: Some("POST".into()),
                path: Some("/rpc".into()),
                body_preview: Some(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#.into()),
                ..HttpMessage::default()
            }),
            ..Flow::default()
        };
        assert_eq!(body_summary(&f).as_deref(), Some("ping"));
        f.kind = FlowKind::Tcp;
        assert_eq!(body_summary(&f), None);
        let g = Flow {
            kind: FlowKind::Grpc,
            grpc: Some(GrpcCall {
                service: "inventory.v1.Inventory".into(),
                method: "Reserve".into(),
                ..GrpcCall::default()
            }),
            ..Flow::default()
        };
        assert_eq!(body_summary(&g).as_deref(), Some("Reserve"));
    }

    #[test]
    fn sessions_fill_it_in_also_for_older_exports() {
        let f = Flow {
            id: 9,
            kind: FlowKind::Http,
            http: Some(HttpMessage {
                is_request: true,
                method: Some("POST".into()),
                path: Some("/invocations".into()),
                body_preview: Some(r#"{"utterance":"what is 2 + 3","context":true}"#.into()),
                ..HttpMessage::default()
            }),
            ..Flow::default()
        };
        // An export written before the field existed: no `body_summary`.
        let flow = serde_json::to_value(&f).unwrap();
        assert!(flow.get("body_summary").is_none());
        let e: crate::SessionExport = serde_json::from_value(serde_json::json!({
            "format": crate::EXPORT_FORMAT,
            "schema": crate::SCHEMA_VERSION,
            "exported_ms": 1,
            "info": {
                "session": "1-1",
                "process": {"pid": 1, "name": "x", "command": "x", "path": null},
                "launched": false,
                "capabilities": serde_json::to_value(crate::capabilities()).unwrap(),
                "earwig_version": "0",
            },
            "flows": [flow],
        }))
        .unwrap();
        let s = crate::Session::open_export(e);
        let flows = s.flows(&crate::Query::default());
        assert_eq!(
            flows[0].body_summary.as_deref(),
            Some("utterance=\"what is 2 + 3\"")
        );
        // Searchable and sortable through the session's queries.
        use crate::table::FlowColumn;
        let q = crate::Query::default().search("2 + 3");
        assert_eq!(s.flows(&q).len(), 1);
        let q = crate::Query::default().filter(FlowColumn::Summary, "utterance");
        assert_eq!(s.flows(&q).len(), 1);
        // And written back out with the export.
        let out = serde_json::to_string(&s.export()).unwrap();
        assert!(
            out.contains(r#""body_summary":"utterance=\"what is 2 + 3\"""#),
            "{out}"
        );
    }
}
