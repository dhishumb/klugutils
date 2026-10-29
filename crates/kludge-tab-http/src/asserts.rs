//! The Assert sub-tab: one check per line, run on the send worker right
//! after the response (and the post script), never on the render path.
//!
//! ```text
//! check    = subject op [value]
//! subject  = status | time | size | body[path] | headers.<name> | header.<name>
//! path     = ( .key | [N] | ["key with spaces"] )*
//! op       = == | != | < | <= | > | >= | contains | !contains
//!          | matches | !matches | exists | !exists
//! value    = a JSON literal (200, "text", true, null) or bare text to the
//!            end of the line; a number may end in ms or s (time < 2s)
//! ```
//!
//! `#` lines and blank lines are skipped. `status`, `time` (ms) and
//! `size` (bytes) are numbers; `headers.<name>` is the first header of
//! that name (any case); `body` alone is the body text, `body.a[0]` a
//! JSON value in it (found without building a tree - `json::Index` scans
//! each container once - and only that value is parsed). `==` compares JSON values (a string compares with the
//! bare text, so `headers.x-count == 5` works); `<` and friends compare
//! numbers; `contains` is a substring for text, a member for an array
//! and a key for an object; `matches` is a regex over the text form.
//!
//! Bruno's `assert` lines work too: `res.status: eq 200` - a subject
//! ending in `:` (`res.status`, `res.responseTime`, `res.body[path]`,
//! `res.headers.<name>`) and Bruno's operators, which kludge lines may
//! use as well: `eq neq gt gte lt lte in notIn contains notContains
//! length matches notMatches startsWith endsWith between isEmpty isNull
//! isUndefined isDefined isTruthy isFalsy isJson isNumber isString
//! isBoolean isArray` (`in` / `between` take `a, b` or a JSON array).
//! Script `test(...)` results join the outcomes with a `test: ` line.

use serde_json::Value;

/// Paths (`.data.items[0]["a b"]`) parse in `kludge_buffer::json`, shared
/// with the response filter and the Cloud tab.
pub(crate) use kludge_buffer::json::{Seg, parse_path};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Contains,
    NotContains,
    Matches,
    NotMatches,
    Exists,
    Missing,
    In,
    NotIn,
    Length,
    StartsWith,
    EndsWith,
    Between,
    IsEmpty,
    IsNull,
    IsTruthy,
    IsFalsy,
    IsJson,
    IsNumber,
    IsString,
    IsBoolean,
    IsArray,
}

impl Op {
    /// The operator words: kludge's (`==`, `!contains`, ...) and Bruno's
    /// (`eq`, `notContains`, `isDefined`, ...); either works on either
    /// line form.
    fn parse(s: &str) -> Option<Op> {
        Some(match s {
            "==" | "eq" => Op::Eq,
            "!=" | "neq" => Op::Ne,
            "<" | "lt" => Op::Lt,
            "<=" | "lte" => Op::Le,
            ">" | "gt" => Op::Gt,
            ">=" | "gte" => Op::Ge,
            "contains" => Op::Contains,
            "!contains" | "notContains" => Op::NotContains,
            "matches" => Op::Matches,
            "!matches" | "notMatches" => Op::NotMatches,
            "exists" | "isDefined" => Op::Exists,
            "!exists" | "isUndefined" => Op::Missing,
            "in" => Op::In,
            "notIn" => Op::NotIn,
            "length" => Op::Length,
            "startsWith" => Op::StartsWith,
            "endsWith" => Op::EndsWith,
            "between" => Op::Between,
            "isEmpty" => Op::IsEmpty,
            "isNull" => Op::IsNull,
            "isTruthy" => Op::IsTruthy,
            "isFalsy" => Op::IsFalsy,
            "isJson" => Op::IsJson,
            "isNumber" => Op::IsNumber,
            "isString" => Op::IsString,
            "isBoolean" => Op::IsBoolean,
            "isArray" => Op::IsArray,
            _ => return None,
        })
    }

    /// Bruno's word for the operator (`.bru` export).
    fn bruno(self) -> &'static str {
        match self {
            Op::Eq => "eq",
            Op::Ne => "neq",
            Op::Lt => "lt",
            Op::Le => "lte",
            Op::Gt => "gt",
            Op::Ge => "gte",
            Op::Contains => "contains",
            Op::NotContains => "notContains",
            Op::Matches => "matches",
            Op::NotMatches => "notMatches",
            Op::Exists => "isDefined",
            Op::Missing => "isUndefined",
            Op::In => "in",
            Op::NotIn => "notIn",
            Op::Length => "length",
            Op::StartsWith => "startsWith",
            Op::EndsWith => "endsWith",
            Op::Between => "between",
            Op::IsEmpty => "isEmpty",
            Op::IsNull => "isNull",
            Op::IsTruthy => "isTruthy",
            Op::IsFalsy => "isFalsy",
            Op::IsJson => "isJson",
            Op::IsNumber => "isNumber",
            Op::IsString => "isString",
            Op::IsBoolean => "isBoolean",
            Op::IsArray => "isArray",
        }
    }

    fn takes_value(self) -> bool {
        !matches!(
            self,
            Op::Exists
                | Op::Missing
                | Op::IsEmpty
                | Op::IsNull
                | Op::IsTruthy
                | Op::IsFalsy
                | Op::IsJson
                | Op::IsNumber
                | Op::IsString
                | Op::IsBoolean
                | Op::IsArray
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Subject {
    Status,
    Time,
    Size,
    Body(Vec<Seg>),
    Header(String),
}

/// A parsed check, ready to run (a `matches` regex compiled once).
pub(crate) struct Check {
    line: String,
    subject: Subject,
    op: Op,
    /// The value as typed (unquoted when it was a JSON string).
    raw: String,
    /// The value as JSON when it parses as a literal.
    json: Option<Value>,
    re: Option<regex::Regex>,
    /// `in` / `notIn` / `between`'s values.
    list: Option<Vec<Value>>,
}

/// One line's result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Outcome {
    /// The check as written (trimmed).
    pub line: String,
    pub pass: bool,
    /// Why it failed (`got 500`, `missing`, `bad check: ...`), or empty.
    pub detail: String,
}

/// The `line` of a script `test(...)` result among the checks.
pub(crate) const TEST_PREFIX: &str = "test: ";

/// The check lines of `text` (no comments, no blanks).
pub(crate) fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
}

/// Parse one check: kludge's `subject op [value]` or Bruno's
/// `res.subject: op [value]`.
pub(crate) fn parse(line: &str) -> Result<Check, String> {
    let line = line.trim();
    let (subject_text, rest) = split_subject(line);
    let subject = match subject_text.strip_suffix(':') {
        Some(bru) => parse_bruno_subject(bru)?,
        None => parse_subject(subject_text)?,
    };
    let rest = rest.trim_start();
    let (op_text, value) = rest
        .split_once(char::is_whitespace)
        .map_or((rest, ""), |(a, b)| (a, b.trim()));
    if op_text.is_empty() {
        return Err(
            "no operator (== != < <= > >= contains matches exists, or Bruno's eq neq ...)".into(),
        );
    }
    let op = Op::parse(op_text).ok_or_else(|| format!("unknown operator `{op_text}`"))?;
    if op.takes_value() && value.is_empty() {
        return Err(format!("`{op_text}` needs a value"));
    }
    if !op.takes_value() && !value.is_empty() {
        return Err(format!("`{op_text}` takes no value"));
    }
    let json = literal(value);
    let raw = match &json {
        Some(Value::String(s)) => s.clone(),
        _ => value.to_string(),
    };
    let re = match op {
        Op::Matches | Op::NotMatches => {
            Some(regex::Regex::new(&raw).map_err(|e| format!("bad regex: {e}"))?)
        }
        _ => None,
    };
    let list = match op {
        Op::In | Op::NotIn | Op::Between => Some(value_list(value)),
        _ => None,
    };
    if op == Op::Between && list.as_ref().is_none_or(|l| l.len() != 2) {
        return Err("`between` needs two values: between 1, 5".into());
    }
    Ok(Check {
        line: line.to_string(),
        subject,
        op,
        raw,
        json,
        re,
        list,
    })
}

/// A value as JSON: a literal (`200`, `"a"`, `true`), or a `'single'`
/// quoted string.
fn literal(value: &str) -> Option<Value> {
    if let Ok(v) = serde_json::from_str::<Value>(value) {
        return Some(v);
    }
    value
        .strip_prefix('\'')
        .and_then(|v| v.strip_suffix('\''))
        .map(|v| Value::String(v.to_string()))
}

/// `in` / `between`'s values: a JSON array, or comma-separated literals.
fn value_list(value: &str) -> Vec<Value> {
    if let Ok(Value::Array(a)) = serde_json::from_str::<Value>(value) {
        return a;
    }
    value
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| literal(s).unwrap_or_else(|| Value::String(s.to_string())))
        .collect()
}

/// Bruno's subjects: `res.status`, `res.responseTime`, `res.body`,
/// `res.body.a[0]`, `res.headers.x-id` / `res.headers["x-id"]`.
fn parse_bruno_subject(s: &str) -> Result<Subject, String> {
    let s = s.trim().replace("['", "[\"").replace("']", "\"]");
    match s.as_str() {
        "res.status" => return Ok(Subject::Status),
        "res.responseTime" => return Ok(Subject::Time),
        "res.body" => return Ok(Subject::Body(Vec::new())),
        _ => {}
    }
    if let Some(name) = s.strip_prefix("res.headers.") {
        return Ok(Subject::Header(name.to_ascii_lowercase()));
    }
    if let Some(p) = s.strip_prefix("res.headers") {
        return match parse_path(p)?.as_slice() {
            [Seg::Key(k)] => Ok(Subject::Header(k.to_ascii_lowercase())),
            _ => Err(format!("`{s}`: one header name")),
        };
    }
    if let Some(p) = s.strip_prefix("res.body")
        && (p.starts_with('.') || p.starts_with('['))
    {
        return Ok(Subject::Body(parse_path(p)?));
    }
    Err(format!(
        "unknown subject `{s}` (res.status, res.responseTime, res.body..., res.headers.<name>)"
    ))
}

/// A check line in Bruno's `assert` form (`res.status: eq 200`) for a
/// `.bru` export; `None` for what Bruno can't say (`size`) or a bad line.
pub(crate) fn to_bruno(line: &str) -> Option<String> {
    let c = parse(line).ok()?;
    let subject = match &c.subject {
        Subject::Status => "res.status".to_string(),
        Subject::Time => "res.responseTime".to_string(),
        Subject::Size => return None,
        Subject::Header(h) => format!("res.headers.{h}"),
        Subject::Body(p) => format!("res.body{}", path_text(p)),
    };
    let (_, rest) = split_subject(line.trim());
    let value = rest
        .trim_start()
        .split_once(char::is_whitespace)
        .map(|(_, v)| v.trim())
        .unwrap_or("");
    Some(if c.op.takes_value() {
        format!("{subject}: {} {value}", c.op.bruno())
    } else {
        format!("{subject}: {}", c.op.bruno())
    })
}

/// A check line as a hurl assert (`export/hurl.rs`): `status == 200`,
/// `duration < 500`, `header "x" contains "y"`, `jsonpath "$.a" == 1`,
/// `body contains "x"` - only where hurl's assert tests the same thing;
/// `None` for the rest (`size`, `in`, `between`, a `contains` on a JSON
/// value - a substring, a member or a key -, a bad line).
pub(crate) fn to_hurl(line: &str) -> Option<String> {
    use crate::export::hurl::{number, quote};
    let c = parse(line).ok()?;
    let query = hurl_subject(&c.subject)?;
    let numeric = matches!(c.subject, Subject::Status | Subject::Time);
    let json_path = matches!(&c.subject, Subject::Body(p) if !p.is_empty());
    let sym = match c.op {
        Op::Eq => "==",
        Op::Ne => "!=",
        Op::Lt => "<",
        Op::Le => "<=",
        Op::Gt => ">",
        Op::Ge => ">=",
        _ => "",
    };
    let predicate = match c.op {
        Op::Eq | Op::Ne | Op::Lt | Op::Le | Op::Gt | Op::Ge if numeric => {
            format!("{sym} {}", number(number_value(&c.raw)?))
        }
        Op::Lt | Op::Le | Op::Gt | Op::Ge if json_path => {
            format!("{sym} {}", number(number_value(&c.raw)?))
        }
        Op::Eq | Op::Ne if json_path => {
            let v = match &c.json {
                Some(Value::Number(n)) => n.to_string(),
                Some(Value::Bool(b)) => b.to_string(),
                Some(Value::Null) => "null".to_string(),
                Some(Value::String(s)) => quote(s),
                Some(_) => return None,
                None => quote(&c.raw),
            };
            format!("{sym} {v}")
        }
        // A header or the body's text: strings.
        Op::Eq | Op::Ne => format!("{sym} {}", quote(&c.raw)),
        Op::Contains if !numeric && !json_path => format!("contains {}", quote(&c.raw)),
        Op::NotContains if !numeric && !json_path => {
            format!("not contains {}", quote(&c.raw))
        }
        Op::Matches if !numeric => format!("matches {}", quote(&c.raw)),
        Op::NotMatches if !numeric => format!("not matches {}", quote(&c.raw)),
        Op::StartsWith if !numeric => format!("startsWith {}", quote(&c.raw)),
        Op::EndsWith if !numeric => format!("endsWith {}", quote(&c.raw)),
        Op::Exists if !numeric => "exists".to_string(),
        Op::Missing if !numeric => "not exists".to_string(),
        Op::IsNull if json_path => "== null".to_string(),
        _ => return None,
    };
    Some(format!("{query} {predicate}"))
}

/// A `vars:post-response` path (`res.body.token`, `res.headers.x-id`,
/// `res.status`, `res.responseTime`) as a hurl capture query; `None` for
/// plain text.
pub(crate) fn hurl_query(expr: &str) -> Option<String> {
    let e = expr.trim();
    if !e.starts_with("res.") {
        return None;
    }
    hurl_subject(&parse_bruno_subject(e).ok()?)
}

/// A subject as a hurl query (`size` has none).
fn hurl_subject(s: &Subject) -> Option<String> {
    use crate::export::hurl::quote;
    Some(match s {
        Subject::Status => "status".to_string(),
        Subject::Time => "duration".to_string(),
        Subject::Size => return None,
        Subject::Header(h) => format!("header {}", quote(h)),
        Subject::Body(p) if p.is_empty() => "body".to_string(),
        Subject::Body(p) => {
            let mut jp = String::from("$");
            for seg in p {
                match seg {
                    Seg::Index(i) => jp.push_str(&format!("[{i}]")),
                    Seg::Key(k)
                        if k.chars()
                            .next()
                            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                            && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') =>
                    {
                        jp.push('.');
                        jp.push_str(k);
                    }
                    Seg::Key(k) if !k.contains(['\'', '\\']) => jp.push_str(&format!("['{k}']")),
                    Seg::Key(_) => return None,
                }
            }
            format!("jsonpath {}", quote(&jp))
        }
    })
}

fn path_text(p: &[Seg]) -> String {
    let mut out = String::new();
    for s in p {
        match s {
            Seg::Index(i) => out.push_str(&format!("[{i}]")),
            Seg::Key(k)
                if k.chars()
                    .all(|c| c.is_alphanumeric() || c == '_' || c == '$') =>
            {
                out.push('.');
                out.push_str(k);
            }
            Seg::Key(k) => out.push_str(&format!("[{}]", Value::String(k.clone()))),
        }
    }
    out
}

/// `res.body.token`, `res.headers.x-id`, `res.status`, `res.responseTime`
/// against a response (a `vars:post-response` value); `None` when the
/// path finds nothing or isn't a `res.` path.
pub(crate) fn res_value(expr: &str, r: &Resp) -> Option<Value> {
    let subject = parse_bruno_subject(expr).ok()?;
    let json = crate::json::Index::new(r.body);
    subject_value(&subject, r, &json)
}

/// Split at the first whitespace outside `["..."]`.
fn split_subject(line: &str) -> (&str, &str) {
    let mut in_quote = false;
    let mut prev = '\0';
    for (i, c) in line.char_indices() {
        match c {
            '"' if prev != '\\' => in_quote = !in_quote,
            c if c.is_whitespace() && !in_quote => return (&line[..i], &line[i..]),
            _ => {}
        }
        prev = c;
    }
    (line, "")
}

fn parse_subject(s: &str) -> Result<Subject, String> {
    Ok(match s {
        "status" => Subject::Status,
        "time" => Subject::Time,
        "size" => Subject::Size,
        "body" => Subject::Body(Vec::new()),
        _ => {
            if let Some(name) = s
                .strip_prefix("headers.")
                .or_else(|| s.strip_prefix("header."))
            {
                if name.is_empty() {
                    return Err("headers.<name>".into());
                }
                return Ok(Subject::Header(name.to_ascii_lowercase()));
            }
            if let Some(p) = s.strip_prefix("body")
                && (p.starts_with('.') || p.starts_with('['))
            {
                return Ok(Subject::Body(parse_path(p)?));
            }
            return Err(format!(
                "unknown subject `{s}` (status, time, size, body..., headers.<name>)"
            ));
        }
    })
}

/// What a check is run against.
pub(crate) struct Resp<'a> {
    pub status: u16,
    pub time_ms: u128,
    pub size: usize,
    pub headers: &'a [(String, String)],
    pub body: &'a str,
}

/// Parse and run every check in `text` against `r`.
pub(crate) fn run(text: &str, r: &Resp) -> Vec<Outcome> {
    let checks: Vec<Result<Check, (String, String)>> = lines(text)
        .map(|l| parse(l).map_err(|e| (l.to_string(), e)))
        .collect();
    run_parsed(&checks, r)
}

/// Run parsed checks (a parse error fails its line).
pub(crate) fn run_parsed(checks: &[Result<Check, (String, String)>], r: &Resp) -> Vec<Outcome> {
    let json = crate::json::Index::new(r.body);
    checks
        .iter()
        .map(|c| match c {
            Ok(c) => eval(c, r, &json),
            Err((line, why)) => Outcome {
                line: line.clone(),
                pass: false,
                detail: format!("bad check: {why}"),
            },
        })
        .collect()
}

fn subject_value(subject: &Subject, r: &Resp, json: &crate::json::Index) -> Option<Value> {
    match subject {
        Subject::Status => Some(Value::from(r.status)),
        Subject::Time => Some(Value::from(r.time_ms as u64)),
        Subject::Size => Some(Value::from(r.size as u64)),
        Subject::Header(name) => r
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| Value::String(v.clone())),
        // Bruno's `res.body` is the parsed body when it is JSON.
        Subject::Body(p) if p.is_empty() => Some(
            serde_json::from_str::<Value>(r.body)
                .ok()
                .filter(|v| v.is_object() || v.is_array())
                .unwrap_or_else(|| Value::String(r.body.to_string())),
        ),
        // Only the value's own text is parsed (`json::Index`).
        Subject::Body(p) => json
            .get(p)
            .and_then(|range| serde_json::from_str(json.text(range)).ok()),
    }
}

fn eval(c: &Check, r: &Resp, json: &crate::json::Index) -> Outcome {
    let got: Option<Value> = match (&c.subject, c.op) {
        // The whole body: parsed for the shape checks, else its text
        // (`contains` / `matches` / `==` on the body).
        (Subject::Body(p), Op::IsJson | Op::IsArray | Op::Length | Op::IsEmpty) if p.is_empty() => {
            subject_value(&c.subject, r, json)
        }
        (Subject::Body(p), _) if p.is_empty() => Some(Value::String(r.body.to_string())),
        (s, _) => subject_value(s, r, json),
    };
    let in_list = |v: &Value| {
        c.list.as_ref().is_some_and(|l| {
            l.iter().any(|e| {
                let probe = Check {
                    line: String::new(),
                    subject: Subject::Status,
                    op: Op::Eq,
                    raw: text_of(e),
                    json: Some(e.clone()),
                    re: None,
                    list: None,
                };
                equal(v, &probe)
            })
        })
    };
    let pass = match (&got, c.op) {
        (None, Op::Missing) => true,
        (None, Op::Ne | Op::NotContains | Op::NotMatches | Op::NotIn | Op::IsFalsy) => true,
        (None, _) => false,
        (Some(_), Op::Exists) => true,
        (Some(_), Op::Missing) => false,
        (Some(v), Op::Eq) => equal(v, c),
        (Some(v), Op::Ne) => !equal(v, c),
        (Some(v), Op::Lt | Op::Le | Op::Gt | Op::Ge) => match (number(v), number_value(&c.raw)) {
            (Some(a), Some(b)) => match c.op {
                Op::Lt => a < b,
                Op::Le => a <= b,
                Op::Gt => a > b,
                _ => a >= b,
            },
            _ => false,
        },
        (Some(v), Op::Contains) => contains(v, c),
        (Some(v), Op::NotContains) => !contains(v, c),
        (Some(v), Op::Matches) => c.re.as_ref().is_some_and(|re| re.is_match(&text_of(v))),
        (Some(v), Op::NotMatches) => !c.re.as_ref().is_some_and(|re| re.is_match(&text_of(v))),
        (Some(v), Op::In) => in_list(v),
        (Some(v), Op::NotIn) => !in_list(v),
        (Some(v), Op::Length) => {
            let n = match v {
                Value::String(s) => Some(s.chars().count()),
                Value::Array(a) => Some(a.len()),
                Value::Object(m) => Some(m.len()),
                _ => None,
            };
            n.zip(number_value(&c.raw))
                .is_some_and(|(n, want)| n as f64 == want)
        }
        (Some(v), Op::StartsWith) => text_of(v).starts_with(&c.raw),
        (Some(v), Op::EndsWith) => text_of(v).ends_with(&c.raw),
        (Some(v), Op::Between) => {
            let bounds = c.list.as_deref().unwrap_or(&[]);
            match (
                number(v),
                bounds.first().and_then(number),
                bounds.get(1).and_then(number),
            ) {
                (Some(x), Some(lo), Some(hi)) => lo <= x && x <= hi,
                _ => false,
            }
        }
        (Some(v), Op::IsEmpty) => match v {
            Value::String(s) => s.is_empty(),
            Value::Array(a) => a.is_empty(),
            Value::Object(m) => m.is_empty(),
            Value::Null => true,
            _ => false,
        },
        (Some(v), Op::IsNull) => v.is_null(),
        (Some(v), Op::IsTruthy) => truthy(v),
        (Some(v), Op::IsFalsy) => !truthy(v),
        (Some(v), Op::IsJson) => v.is_object() || v.is_array(),
        (Some(v), Op::IsNumber) => v.is_number(),
        (Some(v), Op::IsString) => v.is_string(),
        (Some(v), Op::IsBoolean) => v.is_boolean(),
        (Some(v), Op::IsArray) => v.is_array(),
    };
    let detail = if pass {
        String::new()
    } else {
        match &got {
            None => "missing".into(),
            Some(v) => format!("got {}", short(v)),
        }
    };
    Outcome {
        line: c.line.clone(),
        pass,
        detail,
    }
}

/// JavaScript's truthiness.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

fn equal(v: &Value, c: &Check) -> bool {
    if let (Some(a), Some(b)) = (v.as_f64(), c.json.as_ref().and_then(Value::as_f64)) {
        return a == b;
    }
    if let Some(e) = &c.json
        && v == e
    {
        return true;
    }
    matches!(v, Value::String(s) if *s == c.raw)
}

fn contains(v: &Value, c: &Check) -> bool {
    match v {
        Value::String(s) => s.contains(&c.raw),
        Value::Array(a) => a.iter().any(|x| equal(x, c)),
        Value::Object(m) => m.contains_key(&c.raw),
        other => other.to_string().contains(&c.raw),
    }
}

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => number_value(s),
        _ => None,
    }
}

/// `500`, `500ms`, `2s`, `1.5` -> a number (seconds become ms).
fn number_value(s: &str) -> Option<f64> {
    let s = s.trim();
    if let Some(n) = s.strip_suffix("ms") {
        return n.trim().parse().ok();
    }
    if let Some(n) = s.strip_suffix('s') {
        return n.trim().parse::<f64>().ok().map(|x| x * 1000.0);
    }
    s.parse().ok()
}

fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// A value for a failure line, cut to 60 characters.
fn short(v: &Value) -> String {
    let t = v.to_string();
    if t.chars().count() > 60 {
        t.chars().take(57).chain("...".chars()).collect()
    } else {
        t
    }
}

/// `(passed, total)`.
pub(crate) fn tally(o: &[Outcome]) -> (usize, usize) {
    (o.iter().filter(|x| x.pass).count(), o.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resp<'a>(body: &'a str, headers: &'a [(String, String)]) -> Resp<'a> {
        Resp {
            status: 200,
            time_ms: 120,
            size: body.len(),
            headers,
            body,
        }
    }

    /// Checks map to hurl asserts only where hurl tests the same thing.
    #[test]
    fn checks_convert_to_hurl() {
        let h = |l: &str| to_hurl(l);
        assert_eq!(h("status == 200").as_deref(), Some("status == 200"));
        assert_eq!(h("res.status: neq 404").as_deref(), Some("status != 404"));
        assert_eq!(h("time < 2s").as_deref(), Some("duration < 2000"));
        assert_eq!(
            h("headers.X-Id matches ^\\d+$").as_deref(),
            Some("header \"x-id\" matches \"^\\\\d+$\"")
        );
        assert_eq!(
            h("body.items[0][\"a b\"] == 7").as_deref(),
            Some("jsonpath \"$.items[0]['a b']\" == 7")
        );
        assert_eq!(
            h("body.ok == true").as_deref(),
            Some("jsonpath \"$.ok\" == true")
        );
        assert_eq!(
            h("body.n == a b").as_deref(),
            Some("jsonpath \"$.n\" == \"a b\"")
        );
        assert_eq!(
            h("body.n >= 1.5").as_deref(),
            Some("jsonpath \"$.n\" >= 1.5")
        );
        assert_eq!(
            h("body.n !exists").as_deref(),
            Some("jsonpath \"$.n\" not exists")
        );
        assert_eq!(
            h("body contains \"ok\"").as_deref(),
            Some("body contains \"ok\"")
        );
        assert_eq!(
            h("headers.content-type !contains xml").as_deref(),
            Some("header \"content-type\" not contains \"xml\"")
        );
        for none in [
            "size > 10",
            "body.tags contains y",
            "status in 200, 201",
            "body.m == {\"k\":1}",
            "nonsense",
        ] {
            assert_eq!(h(none), None, "{none}");
        }
        assert_eq!(
            hurl_query("res.body.token").as_deref(),
            Some("jsonpath \"$.token\"")
        );
        assert_eq!(
            hurl_query("res.headers.x-id").as_deref(),
            Some("header \"x-id\"")
        );
        assert_eq!(hurl_query("plain text"), None);
    }

    #[test]
    fn the_grammar_passes_and_fails_what_it_says() {
        let h = vec![
            ("Content-Type".to_string(), "application/json".to_string()),
            ("X-Id".to_string(), "4711".to_string()),
        ];
        let body =
            r#"{"items":[{"id":7,"name":"a b"}],"ok":true,"n":null,"tags":["x","y"],"m":{"k":1}}"#;
        let r = resp(body, &h);
        let text = "\
# a comment
status == 200
status != 404
time < 500ms
time < 1s
size > 10
body.items[0].id exists
body.items[0].id == 7
body.items[0][\"name\"] == \"a b\"
body.items[0].name == a b
body.ok == true
body.n exists
body.nope !exists
body.tags contains \"y\"
body.m contains k
headers.x-id matches ^\\d+$
header.content-type contains json
headers.X-Id == 4711
body contains \"ok\"
status == 201
body.items[1].id exists
headers.x-id < 10
body.items[0].name !contains a
status ~ 200
nope == 1
";
        let out = run(text, &r);
        let fails: Vec<&str> = out
            .iter()
            .filter(|o| !o.pass)
            .map(|o| o.line.as_str())
            .collect();
        assert_eq!(
            fails,
            vec![
                "status == 201",
                "body.items[1].id exists",
                "headers.x-id < 10",
                "body.items[0].name !contains a",
                "status ~ 200",
                "nope == 1",
            ],
            "{out:#?}"
        );
        assert_eq!(out.len(), 24);
        let by = |l: &str| out.iter().find(|o| o.line == l).unwrap().detail.clone();
        assert_eq!(by("status == 201"), "got 200");
        assert_eq!(by("body.items[1].id exists"), "missing");
        assert!(by("status ~ 200").starts_with("bad check: unknown operator"));
        assert!(by("nope == 1").starts_with("bad check: unknown subject"));
        assert_eq!(tally(&out), (18, 24));
    }

    /// Plan test 2: Bruno's `assert` grammar with every operator it has,
    /// each once passing and once failing.
    #[test]
    fn every_bruno_operator_evaluates() {
        let h = vec![
            ("Content-Type".to_string(), "application/json".to_string()),
            ("X-Id".to_string(), "4711".to_string()),
        ];
        let body = r#"{"id":7,"name":"Ada Lovelace","tags":["x","y"],"empty":"","none":null,"ok":true,"zero":0,"m":{"k":1},"list":[]}"#;
        let r = resp(body, &h);
        let pass = "\
res.status: eq 200
res.status: neq 404
res.status: gt 199
res.status: gte 200
res.status: lt 201
res.status: lte 200
res.status: in 200, 201
res.status: notIn 404, 500
res.body.name: contains Lovelace
res.body.name: notContains Babbage
res.body.tags: length 2
res.body.name: matches ^Ada
res.body.name: notMatches ^Bob
res.body.name: startsWith Ada
res.body.name: endsWith lace
res.body.id: between 1, 10
res.body.empty: isEmpty
res.body.none: isNull
res.body.nope: isUndefined
res.body.id: isDefined
res.body.ok: isTruthy
res.body.zero: isFalsy
res.body.m: isJson
res.body.id: isNumber
res.body.name: isString
res.body.ok: isBoolean
res.body.tags: isArray
res.body: isJson
res.headers.x-id: eq 4711
res.headers[\"content-type\"]: contains json
res.responseTime: lt 1000
res.body.name: eq \"Ada Lovelace\"
res.body.tags[0]: eq 'x'
res.body.list: isEmpty
";
        let out = run(pass, &r);
        let failed: Vec<&Outcome> = out.iter().filter(|o| !o.pass).collect();
        assert!(failed.is_empty(), "{failed:#?}");
        assert_eq!(out.len(), pass.lines().count());
        let fail = "\
res.status: eq 201
res.status: neq 200
res.status: gt 200
res.status: gte 201
res.status: lt 200
res.status: lte 199
res.status: in 201, 202
res.status: notIn 200
res.body.name: contains Babbage
res.body.name: notContains Ada
res.body.tags: length 3
res.body.name: matches ^Bob
res.body.name: notMatches ^Ada
res.body.name: startsWith Bob
res.body.name: endsWith Ada
res.body.id: between 8, 10
res.body.name: isEmpty
res.body.id: isNull
res.body.id: isUndefined
res.body.nope: isDefined
res.body.zero: isTruthy
res.body.ok: isFalsy
res.body.id: isJson
res.body.name: isNumber
res.body.id: isString
res.body.id: isBoolean
res.body.m: isArray
";
        let out = run(fail, &r);
        let passed: Vec<&Outcome> = out.iter().filter(|o| o.pass).collect();
        assert!(passed.is_empty(), "{passed:#?}");
        assert_eq!(out.len(), fail.lines().count());
        // Bad lines say why.
        let out = run(
            "res.status: between 1\nres.nope: eq 1\nres.status: isNull 3",
            &r,
        );
        assert!(
            out.iter().all(|o| o.detail.starts_with("bad check:")),
            "{out:#?}"
        );
    }

    /// kludge lines export to Bruno's form; what Bruno can't say doesn't.
    #[test]
    fn checks_convert_to_bruno() {
        assert_eq!(
            to_bruno("status == 200").as_deref(),
            Some("res.status: eq 200")
        );
        assert_eq!(
            to_bruno("body.items[0].id exists").as_deref(),
            Some("res.body.items[0].id: isDefined")
        );
        assert_eq!(
            to_bruno("headers.x-id matches ^\\d+$").as_deref(),
            Some("res.headers.x-id: matches ^\\d+$")
        );
        assert_eq!(
            to_bruno("time < 500ms").as_deref(),
            Some("res.responseTime: lt 500ms")
        );
        assert_eq!(to_bruno("size > 10"), None);
        assert_eq!(
            to_bruno("res.body.a: isString").as_deref(),
            Some("res.body.a: isString")
        );
        // A post-response var path.
        let h = vec![("X-A".to_string(), "b".to_string())];
        let r = resp(r#"{"token":"t","n":[1,{"x":2}]}"#, &h);
        assert_eq!(res_value("res.body.token", &r), Some(Value::from("t")));
        assert_eq!(res_value("res.body.n[1].x", &r), Some(Value::from(2)));
        assert_eq!(res_value("res.headers.x-a", &r), Some(Value::from("b")));
        assert_eq!(res_value("res.status", &r), Some(Value::from(200)));
        assert_eq!(res_value("res.body.nope", &r), None);
    }

    #[test]
    fn paths_parse() {
        assert_eq!(
            parse_path(".data.items[0][\"a b\"]").unwrap(),
            vec![
                Seg::Key("data".into()),
                Seg::Key("items".into()),
                Seg::Index(0),
                Seg::Key("a b".into())
            ]
        );
        assert_eq!(parse_path("items[2]").unwrap().len(), 2);
        assert_eq!(parse_path("").unwrap(), vec![]);
        assert_eq!(parse_path(".").unwrap(), vec![]);
        assert!(parse_path(".a[x]").is_err());
        assert!(parse_path(".a[\"b").is_err());
    }

    /// The gate: 20 checks on a 100 KB JSON body under 1 ms (release):
    /// `CARGO_TARGET_DIR=target/probe cargo test --release -p
    /// kludge-tab-http probe_asserts -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn probe_asserts() {
        let mut body = String::from("{\"items\":[");
        let mut i = 0;
        while body.len() < 100 * 1024 {
            if i > 0 {
                body.push(',');
            }
            body.push_str(&format!(
                "{{\"id\":{i},\"name\":\"item {i}\",\"tags\":[\"a\",\"b\"],\"ok\":true}}"
            ));
            i += 1;
        }
        body.push_str("],\"total\":");
        body.push_str(&i.to_string());
        body.push('}');
        let h = vec![
            ("content-type".to_string(), "application/json".to_string()),
            ("x-request-id".to_string(), "123456".to_string()),
        ];
        let text = format!(
            "status == 200\nstatus < 300\ntime < 500ms\nsize > 1000\n\
             headers.content-type contains json\nheaders.x-request-id matches ^\\d+$\n\
             body.total == {i}\nbody.items[0].id == 0\nbody.items[0].name == \"item 0\"\n\
             body.items[10].tags contains \"a\"\nbody.items[{last}].id exists\n\
             body.items[{last}].ok == true\nbody.items[{i}].id !exists\n\
             body.items[5].name matches ^item \\d+$\nbody.items[6].name !contains zz\n\
             body.items[7] contains id\nbody.total > 10\nbody.total != 0\n\
             body.items[100].id >= 100\nbody.items[200].name matches 200$",
            last = i - 1
        );
        assert_eq!(lines(&text).count(), 20);
        let r = Resp {
            status: 200,
            time_ms: 42,
            size: body.len(),
            headers: &h,
            body: &body,
        };
        let out = run(&text, &r);
        assert!(out.iter().all(|o| o.pass), "{out:#?}");
        let n = 200u32;
        let t0 = std::time::Instant::now();
        for _ in 0..n {
            std::hint::black_box(run(&text, &r));
        }
        let parse_and_run = t0.elapsed() / n;
        let parsed: Vec<_> = lines(&text)
            .map(|l| parse(l).map_err(|e| (l.to_string(), e)))
            .collect();
        let t0 = std::time::Instant::now();
        for _ in 0..n {
            std::hint::black_box(run_parsed(&parsed, &r));
        }
        let run_only = t0.elapsed() / n;
        let t0 = std::time::Instant::now();
        for _ in 0..n {
            std::hint::black_box(serde_json::from_str::<Value>(&body).unwrap());
        }
        println!(
            "(a serde_json Value of the body alone: {:?})",
            t0.elapsed() / n
        );
        let t0 = std::time::Instant::now();
        for _ in 0..n {
            std::hint::black_box(serde_json::from_str::<serde::de::IgnoredAny>(&body).unwrap());
        }
        println!("(validating the body alone: {:?})", t0.elapsed() / n);
        let segs = parse_path(&format!(".items[{}].id", i - 1)).unwrap();
        let t0 = std::time::Instant::now();
        for _ in 0..n {
            std::hint::black_box(crate::json::value_range(&body, &segs));
        }
        println!("(one scan to the last item: {:?})", t0.elapsed() / n);
        println!(
            "probe asserts: 20 checks, {} KB JSON body ({i} items)\n\
             parse + run   {parse_and_run:?}  [gate < 1 ms]\n\
             run (parsed)  {run_only:?}",
            body.len() / 1024
        );
        assert!(parse_and_run.as_micros() < 1000, "{parse_and_run:?}");
    }
}
