//! Making body previews readable: AWS event streams decoded to one line
//! per event, and JSON indented for the details pane.
//!
//! Both work on what earwig keeps of a body (a bounded preview, possibly
//! cut mid-way) and never fail: input they do not recognise gives `None`
//! and the caller shows the text as it is.

use crate::net::http::printable;

/// The content type of AWS's binary event-stream framing
/// (`ConverseStream`, `InvokeModelWithResponseStream`, S3 Select,
/// Transcribe, ...).
pub const EVENT_STREAM: &str = "application/vnd.amazon.eventstream";

/// A body preview as text: an AWS event stream decoded to one line per
/// event ([`event_stream_text`]) when the bytes are one, else the bytes
/// as UTF-8 with control characters shown as `·`.
pub fn preview_text(raw: &[u8]) -> String {
    event_stream_text(raw).unwrap_or_else(|| printable(raw))
}

/// Header value types of the event-stream framing.
fn header_value(b: &[u8], at: usize) -> Option<(String, usize)> {
    let t = *b.get(at)?;
    let v = at + 1;
    let fixed = |n: usize| -> Option<(String, usize)> {
        let bytes = b.get(v..v + n)?;
        let mut x: i64 = 0;
        for &byte in bytes {
            x = (x << 8) | i64::from(byte);
        }
        // Sign-extend the smaller integers.
        let shift = 64 - 8 * n as u32;
        Some((((x << shift) >> shift).to_string(), v + n))
    };
    match t {
        0 => Some(("true".into(), v)),
        1 => Some(("false".into(), v)),
        2 => fixed(1),
        3 => fixed(2),
        4 => fixed(4),
        5 | 8 => fixed(8),
        6 | 7 => {
            let len = u16::from_be_bytes([*b.get(v)?, *b.get(v + 1)?]) as usize;
            let s = b.get(v + 2..v + 2 + len)?;
            let text = if t == 7 {
                String::from_utf8_lossy(s).into_owned()
            } else {
                format!("[{len} bytes]")
            };
            Some((text, v + 2 + len))
        }
        9 => {
            let s = b.get(v..v + 16)?;
            Some((s.iter().map(|x| format!("{x:02x}")).collect(), v + 16))
        }
        _ => None,
    }
}

fn crc32(b: &[u8]) -> u32 {
    let mut c = flate2::Crc::new();
    c.update(b);
    c.sum()
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// One event-stream message: its headers and payload.
struct Message<'a> {
    headers: Vec<(String, String)>,
    payload: &'a [u8],
}

/// The messages at the start of `b`, and how many bytes they used. Stops
/// at the first frame that is incomplete or fails its prelude checksum.
fn messages(b: &[u8]) -> (Vec<Message<'_>>, usize) {
    let mut out = Vec::new();
    let mut at = 0;
    while let (Some(total), Some(hlen), Some(pcrc)) =
        (be32(b, at), be32(b, at + 4), be32(b, at + 8))
    {
        let (total, hlen) = (total as usize, hlen as usize);
        if total < 16 || hlen + 16 > total || crc32(&b[at..at + 8]) != pcrc {
            break;
        }
        let Some(frame) = b.get(at..at + total) else {
            break;
        };
        let mut headers = Vec::new();
        let mut h = 12;
        while h < 12 + hlen {
            let Some(&nlen) = frame.get(h) else { break };
            let Some(name) = frame.get(h + 1..h + 1 + nlen as usize) else {
                break;
            };
            let Some((value, next)) = header_value(frame, h + 1 + nlen as usize) else {
                break;
            };
            headers.push((String::from_utf8_lossy(name).into_owned(), value));
            h = next;
        }
        out.push(Message {
            headers,
            payload: &frame[12 + hlen..total - 4],
        });
        at += total;
    }
    (out, at)
}

/// Does `b` start with an event-stream frame (lengths and prelude
/// checksum agree)?
pub fn is_event_stream(b: &[u8]) -> bool {
    matches!((be32(b, 0), be32(b, 4), be32(b, 8)), (Some(t), Some(h), Some(c))
        if t >= 16 && h + 16 <= t && crc32(&b[..8]) == c)
}

/// Drop Bedrock's `"p"` padding field (random letters that hide the
/// length of each event) from a JSON event payload.
fn without_padding(json: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(json) {
        Ok(serde_json::Value::Object(mut m)) => {
            m.remove("p");
            serde_json::Value::Object(m).to_string()
        }
        _ => json.to_string(),
    }
}

/// Decode an AWS event stream (`application/vnd.amazon.eventstream`) to
/// one line per message: `event contentBlockDelta {"delta":{"text":"Hi"}}`
/// (`exception <type>` / `error <code>` for failures). Payloads that are
/// base64 `bytes` of JSON (InvokeModelWithResponseStream's `chunk`) are
/// decoded too. A frame cut by the end of the preview is noted. `None`
/// when `b` does not start with a valid frame.
pub fn event_stream_text(b: &[u8]) -> Option<String> {
    if !is_event_stream(b) {
        return None;
    }
    let (msgs, used) = messages(b);
    let mut out = String::new();
    for m in &msgs {
        let get = |k: &str| {
            m.headers
                .iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.as_str())
        };
        let (kind, name) = match get(":message-type") {
            Some("exception") => ("exception", get(":exception-type")),
            Some("error") => ("error", get(":error-code")),
            _ => ("event", get(":event-type")),
        };
        out.push_str(kind);
        out.push(' ');
        out.push_str(name.unwrap_or("?"));
        let text = String::from_utf8_lossy(m.payload);
        let mut body = without_padding(text.trim());
        // InvokeModelWithResponseStream: {"bytes":"<base64 JSON>"}.
        if let Ok(serde_json::Value::Object(o)) = serde_json::from_str(&body)
            && let Some(serde_json::Value::String(b64)) = o.get("bytes")
            && let Some(decoded) = base64_decode(b64)
            && let Ok(inner) = std::str::from_utf8(&decoded)
        {
            body = without_padding(inner.trim());
        }
        if let Some(msg) = get(":error-message") {
            out.push_str(&format!(" {msg}"));
        }
        if !body.is_empty() {
            out.push(' ');
            out.push_str(&printable(body.as_bytes()));
        }
        out.push('\n');
    }
    if used < b.len() {
        out.push_str(&format!(
            "[{} more bytes: a frame the preview cut]\n",
            b.len() - used
        ));
    }
    Some(out)
}

/// Standard base64 (with or without padding); `None` on other input.
fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let s = s.trim_end_matches('=').as_bytes();
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    for chunk in s.chunks(4) {
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            n |= val(c)? << (18 - 6 * i);
        }
        let bytes = n.to_be_bytes();
        match chunk.len() {
            4 => out.extend_from_slice(&bytes[1..4]),
            3 => out.extend_from_slice(&bytes[1..3]),
            2 => out.push(bytes[1]),
            _ => return None,
        }
    }
    Some(out)
}

/// The deepest level [`pretty_json`] indents; deeper levels are written
/// at this one.
pub const MAX_INDENT: usize = 32;

/// Indent JSON for reading, tolerating what a bounded preview does to it:
/// cut off at the end, or several documents one per line (NDJSON, whose
/// lines are kept one per line). Strings are copied as they are. `None`
/// when the text does not start like a JSON object or array, or when it
/// is already spread over lines (NDJSON or already indented).
pub fn pretty_json(text: &str) -> Option<String> {
    let t = text.trim();
    if !(t.starts_with('{') || t.starts_with('[')) {
        return None;
    }
    // Several lines: NDJSON (one document per line reads best as it is)
    // or JSON that is indented already.
    if t.lines().filter(|l| !l.trim().is_empty()).count() > 1 {
        return None;
    }
    let mut out = String::with_capacity(t.len() * 2);
    let mut depth: usize = 0;
    let mut in_str = false;
    let mut escaped = false;
    let mut chars = t.chars().peekable();
    // Indentation stops growing past MAX_INDENT levels: a body of
    // brackets nested thousands deep would otherwise indent quadratically
    // (16 KB of `[` is a quarter of a gigabyte of spaces).
    let newline = |out: &mut String, depth: usize| {
        out.push('\n');
        for _ in 0..depth.min(MAX_INDENT) {
            out.push_str("  ");
        }
    };
    while let Some(c) = chars.next() {
        if in_str {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => {
                in_str = true;
                out.push(c);
            }
            '{' | '[' => {
                out.push(c);
                // Keep `{}` and `[]` on one line.
                while chars.peek().is_some_and(|n| n.is_whitespace()) {
                    chars.next();
                }
                if matches!(chars.peek(), Some('}') | Some(']')) {
                    out.push(chars.next().unwrap_or(' '));
                } else {
                    depth += 1;
                    newline(&mut out, depth);
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                newline(&mut out, depth);
                out.push(c);
            }
            ',' => {
                out.push(c);
                newline(&mut out, depth);
            }
            ':' => out.push_str(": "),
            c if c.is_whitespace() => {}
            c => out.push(c),
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_nesting_indents_no_further_than_max_indent() {
        let deep = format!("{}{}", "[".repeat(16 * 1024), "]".repeat(16 * 1024));
        let out = pretty_json(&deep).unwrap();
        // Linear in the input: each bracket on its own line, at most
        // MAX_INDENT levels of two spaces.
        assert!(
            out.len() <= deep.len() * (2 + 2 * MAX_INDENT),
            "{} bytes",
            out.len()
        );
        assert!(out.lines().all(|l| l.len() <= 2 * MAX_INDENT + 2)); // `[]` innermost
        // Ordinary JSON reads as before.
        assert_eq!(
            pretty_json("{\"a\":[1]}").unwrap(),
            "{\n  \"a\": [\n    1\n  ]\n}"
        );
    }

    /// One event-stream frame, as AWS encodes it.
    pub(crate) fn frame(headers: &[(&str, &str)], payload: &[u8]) -> Vec<u8> {
        let mut h = Vec::new();
        for (k, v) in headers {
            h.push(k.len() as u8);
            h.extend_from_slice(k.as_bytes());
            h.push(7);
            h.extend_from_slice(&(v.len() as u16).to_be_bytes());
            h.extend_from_slice(v.as_bytes());
        }
        let total = 12 + h.len() + payload.len() + 4;
        let mut f = Vec::new();
        f.extend_from_slice(&(total as u32).to_be_bytes());
        f.extend_from_slice(&(h.len() as u32).to_be_bytes());
        let pc = crc32(&f);
        f.extend_from_slice(&pc.to_be_bytes());
        f.extend_from_slice(&h);
        f.extend_from_slice(payload);
        let mc = crc32(&f);
        f.extend_from_slice(&mc.to_be_bytes());
        f
    }

    fn event(kind: &str, json: &str) -> Vec<u8> {
        frame(
            &[
                (":event-type", kind),
                (":content-type", "application/json"),
                (":message-type", "event"),
            ],
            json.as_bytes(),
        )
    }

    #[test]
    fn converse_stream_events_are_lines_without_padding() {
        // The shape of a real ConverseStream answer (Bedrock, us-east-1).
        let mut b = event("messageStart", r#"{"p":"abcdefghij","role":"assistant"}"#);
        b.extend(event(
            "contentBlockDelta",
            r#"{"contentBlockIndex":0,"delta":{"text":"1"},"p":"abcde"}"#,
        ));
        b.extend(event(
            "metadata",
            r#"{"metrics":{"latencyMs":403},"p":"abc","usage":{"inputTokens":19,"outputTokens":13,"totalTokens":32}}"#,
        ));
        let t = event_stream_text(&b).unwrap();
        let lines: Vec<&str> = t.lines().collect();
        assert_eq!(lines[0], r#"event messageStart {"role":"assistant"}"#);
        assert_eq!(
            lines[1],
            r#"event contentBlockDelta {"contentBlockIndex":0,"delta":{"text":"1"}}"#
        );
        assert!(
            lines[2].starts_with("event metadata {") && lines[2].contains("\"outputTokens\":13")
        );
        assert!(!t.contains("\"p\""));
        assert_eq!(preview_text(&b), t);
    }

    #[test]
    fn cut_frames_exceptions_and_bytes_payloads() {
        let mut b = event("chunk", r#"{"bytes":"eyJ0eXBlIjoibWVzc2FnZV9zdG9wIn0="}"#);
        b.extend(frame(
            &[
                (":exception-type", "throttlingException"),
                (":message-type", "exception"),
            ],
            br#"{"message":"Too many requests"}"#,
        ));
        let cut = b.len() - 5;
        let full = event_stream_text(&b).unwrap();
        assert!(
            full.starts_with(r#"event chunk {"type":"message_stop"}"#),
            "{full}"
        );
        assert!(full.contains(r#"exception throttlingException {"message":"Too many requests"}"#));
        let t = event_stream_text(&b[..cut]).unwrap();
        assert!(t.contains("more bytes: a frame the preview cut"), "{t}");
        // Not an event stream: plain text, garbage, short input.
        assert_eq!(event_stream_text(b"{\"a\":1}"), None);
        assert_eq!(
            event_stream_text(&[0, 0, 0, 20, 0, 0, 0, 0, 1, 2, 3, 4]),
            None
        );
        assert_eq!(event_stream_text(&[0, 1]), None);
        for n in 0..b.len() {
            let _ = event_stream_text(&b[..n]);
        }
    }

    #[test]
    fn json_is_indented_even_when_cut() {
        let p = pretty_json(r#"{"a":1,"b":[1,2],"c":{},"d":"x,y:{z}"}"#).unwrap();
        assert_eq!(
            p,
            "{\n  \"a\": 1,\n  \"b\": [\n    1,\n    2\n  ],\n  \"c\": {},\n  \"d\": \"x,y:{z}\"\n}"
        );
        let cut = pretty_json(r#"{"requestId":"r1","response":{"prices":{"AAPL":1"#).unwrap();
        assert!(cut.ends_with("\"AAPL\": 1"), "{cut}");
        assert_eq!(pretty_json("hello"), None);
        assert_eq!(pretty_json("{\"a\":1}\n{\"a\":2}\n"), None);
        assert_eq!(
            pretty_json(r#"{"s":"a\"b,"}"#).unwrap(),
            "{\n  \"s\": \"a\\\"b,\"\n}"
        );
    }
}
