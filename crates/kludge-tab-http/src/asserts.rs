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

use serde_json::Value;

/// One segment of a JSON path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Seg {
    Key(String),
    Index(usize),
}

/// Parse a path like `.data.items[0]["a b"]` (a leading `.` optional).
pub(crate) fn parse_path(p: &str) -> Result<Vec<Seg>, String> {
    let b = p.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < b.len() {
        match b[i] {
            b'.' => {
                i += 1;
                let start = i;
                while i < b.len() && b[i] != b'.' && b[i] != b'[' {
                    i += 1;
                }
                if i > start {
                    out.push(Seg::Key(p[start..i].to_string()));
                } else if i < b.len() && b[i] != b'[' {
                    return Err(format!("empty key at {start}"));
                }
            }
            b'[' => {
                i += 1;
                if i < b.len() && b[i] == b'"' {
                    let mut key = String::new();
                    i += 1;
                    loop {
                        match b.get(i) {
                            None => return Err("unclosed \" in [\"...\"]".into()),
                            Some(b'\\') if i + 1 < b.len() => {
                                key.push(b[i + 1] as char);
                                i += 2;
                            }
                            Some(b'"') => {
                                i += 1;
                                break;
                            }
                            Some(_) => {
                                let ch = p[i..].chars().next().unwrap_or(' ');
                                key.push(ch);
                                i += ch.len_utf8();
                            }
                        }
                    }
                    if b.get(i) != Some(&b']') {
                        return Err("expected ] after the key".into());
                    }
                    i += 1;
                    out.push(Seg::Key(key));
                } else {
                    let start = i;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                    if i == start || b.get(i) != Some(&b']') {
                        return Err(format!("expected [N] at {}", start - 1));
                    }
                    let n = p[start..i]
                        .parse()
                        .map_err(|_| "index too big".to_string())?;
                    i += 1;
                    out.push(Seg::Index(n));
                }
            }
            _ if i == 0 => {
                // `items[0]` without the leading dot.
                let start = i;
                while i < b.len() && b[i] != b'.' && b[i] != b'[' {
                    i += 1;
                }
                out.push(Seg::Key(p[start..i].to_string()));
            }
            c => return Err(format!("unexpected `{}` at {i}", c as char)),
        }
    }
    Ok(out)
}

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
}

impl Op {
    fn parse(s: &str) -> Option<Op> {
        Some(match s {
            "==" => Op::Eq,
            "!=" => Op::Ne,
            "<" => Op::Lt,
            "<=" => Op::Le,
            ">" => Op::Gt,
            ">=" => Op::Ge,
            "contains" => Op::Contains,
            "!contains" => Op::NotContains,
            "matches" => Op::Matches,
            "!matches" => Op::NotMatches,
            "exists" => Op::Exists,
            "!exists" => Op::Missing,
            _ => return None,
        })
    }

    fn takes_value(self) -> bool {
        !matches!(self, Op::Exists | Op::Missing)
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

/// The check lines of `text` (no comments, no blanks).
pub(crate) fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
}

/// Parse one check.
pub(crate) fn parse(line: &str) -> Result<Check, String> {
    let line = line.trim();
    let (subject_text, rest) = split_subject(line);
    let subject = parse_subject(subject_text)?;
    let rest = rest.trim_start();
    let (op_text, value) = rest
        .split_once(char::is_whitespace)
        .map_or((rest, ""), |(a, b)| (a, b.trim()));
    if op_text.is_empty() {
        return Err("no operator (== != < <= > >= contains matches exists)".into());
    }
    let op = Op::parse(op_text).ok_or_else(|| format!("unknown operator `{op_text}`"))?;
    if op.takes_value() && value.is_empty() {
        return Err(format!("`{op_text}` needs a value"));
    }
    if !op.takes_value() && !value.is_empty() {
        return Err(format!("`{op_text}` takes no value"));
    }
    let json = serde_json::from_str::<Value>(value).ok();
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
    Ok(Check {
        line: line.to_string(),
        subject,
        op,
        raw,
        json,
        re,
    })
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

fn eval(c: &Check, r: &Resp, json: &crate::json::Index) -> Outcome {
    let got: Option<Value> = match &c.subject {
        Subject::Status => Some(Value::from(r.status)),
        Subject::Time => Some(Value::from(r.time_ms as u64)),
        Subject::Size => Some(Value::from(r.size as u64)),
        Subject::Header(name) => r
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| Value::String(v.clone())),
        Subject::Body(p) if p.is_empty() => Some(Value::String(r.body.to_string())),
        // Only the value's own text is parsed (`json::Index`).
        Subject::Body(p) => json
            .get(p)
            .and_then(|range| serde_json::from_str(json.text(range)).ok()),
    };
    let pass = match (&got, c.op) {
        (None, Op::Missing) => true,
        (None, Op::Ne | Op::NotContains | Op::NotMatches) => true,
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
