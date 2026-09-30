//! JSON helpers shared by the body editor (`=`, `:w`) and the response
//! view: an order-preserving 2-space pretty printer that also yields the
//! line index and the fold ranges in the same pass, and the position of
//! the first syntax error.
//!
//! Not `serde_json::to_string_pretty`: without the `preserve_order`
//! feature a `Value` re-sorts object keys, and a 2 MB response would be
//! parsed into a tree only to be printed again. The re-indenter copies
//! strings and numbers byte for byte (`1.5e3` stays `1.5e3`), so for
//! input whose keys are already in order, with plain numbers, the output
//! is exactly serde_json's pretty form
//! (`matches_serde_pretty_for_ordered_input` pins it).

use kludge_buffer::folds::FoldRange;

/// Pretty-printed JSON: the text, the byte offset each line starts at,
/// and one fold per multi-line object / array (header = the opener's
/// line, end = the closer's).
pub(crate) struct Pretty {
    pub text: String,
    pub starts: Vec<u32>,
    pub folds: Vec<FoldRange>,
}

/// The first syntax error in `src` as `line L col C: message`, or `None`
/// when `src` is one valid JSON value.
pub(crate) fn error_at(src: &str) -> Option<String> {
    match serde_json::from_str::<serde::de::IgnoredAny>(src) {
        Ok(_) => None,
        Err(e) => {
            let msg = e.to_string();
            // serde_json appends " at line L column C"; say it once.
            let msg = msg
                .rsplit_once(" at line ")
                .map(|(m, _)| m.to_string())
                .unwrap_or(msg);
            Some(format!("line {} col {}: {msg}", e.line(), e.column()))
        }
    }
}

/// `src` re-indented at 2 spaces, or `None` if it isn't valid JSON.
pub(crate) fn pretty(src: &str) -> Option<Pretty> {
    if error_at(src).is_some() {
        return None;
    }
    Some(reindent(src))
}

/// The 2-space form of `src`, assumed valid (checked by [`pretty`]).
fn reindent(src: &str) -> Pretty {
    let b = src.as_bytes();
    let n = b.len();
    let mut out: Vec<u8> = Vec::with_capacity(n + n / 2);
    let mut starts: Vec<u32> = vec![0];
    let mut folds: Vec<FoldRange> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    let mut depth = 0usize;
    let newline = |out: &mut Vec<u8>, starts: &mut Vec<u32>, depth: usize| {
        out.push(b'\n');
        starts.push(out.len() as u32);
        out.extend(std::iter::repeat_n(b' ', depth * 2));
    };
    let mut i = 0;
    while i < n {
        let c = b[i];
        match c {
            b'"' => {
                let mut j = i + 1;
                while j < n {
                    match b[j] {
                        b'\\' => j += 2,
                        b'"' => break,
                        _ => j += 1,
                    }
                }
                let end = j.min(n - 1);
                out.extend_from_slice(&b[i..=end]);
                i = end + 1;
                continue;
            }
            b' ' | b'\t' | b'\n' | b'\r' => {}
            b'{' | b'[' => {
                let close = if c == b'{' { b'}' } else { b']' };
                let mut k = i + 1;
                while k < n && matches!(b[k], b' ' | b'\t' | b'\n' | b'\r') {
                    k += 1;
                }
                if k < n && b[k] == close {
                    out.push(c);
                    out.push(close);
                    i = k + 1;
                    continue;
                }
                out.push(c);
                open.push(starts.len() - 1);
                depth += 1;
                newline(&mut out, &mut starts, depth);
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                newline(&mut out, &mut starts, depth);
                out.push(c);
                if let Some(start) = open.pop() {
                    folds.push(FoldRange {
                        start,
                        end: starts.len() - 1,
                    });
                }
            }
            b',' => {
                out.push(b',');
                newline(&mut out, &mut starts, depth);
            }
            b':' => out.extend_from_slice(b": "),
            _ => out.push(c),
        }
        i += 1;
    }
    folds.sort_by_key(|f| f.start);
    // Only whole strings and ASCII structure were copied, so this is
    // still UTF-8.
    let text = String::from_utf8(out).unwrap_or_default();
    Pretty {
        text,
        starts,
        folds,
    }
}

/// Byte offsets of each line start in `text` (split on `\n`).
pub(crate) fn line_starts(text: &str) -> Vec<u32> {
    let mut v = vec![0u32];
    v.extend(
        text.bytes()
            .enumerate()
            .filter(|(_, b)| *b == b'\n')
            .map(|(i, _)| i as u32 + 1),
    );
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_serde_pretty_for_ordered_input() {
        for src in [
            r#"{"a":1,"b":[1,2]}"#,
            r#"[]"#,
            r#"{"a":{},"b":[],"c":[{"d":null,"e":true}],"f":"x,y:{z}"}"#,
            r#"  { "k" : "esc \" quote" , "n" : -1.5 }  "#,
            r#""just a string""#,
        ] {
            let ours = pretty(src).unwrap().text;
            let v: serde_json::Value = serde_json::from_str(src).unwrap();
            assert_eq!(ours, serde_json::to_string_pretty(&v).unwrap(), "{src}");
        }
    }

    #[test]
    fn keeps_key_order_and_yields_lines_and_folds() {
        let p = pretty(r#"{"z":1,"a":[1,2]}"#).unwrap();
        assert_eq!(p.text, "{\n  \"z\": 1,\n  \"a\": [\n    1,\n    2\n  ]\n}");
        assert_eq!(p.starts, line_starts(&p.text));
        assert_eq!(
            p.folds,
            vec![
                FoldRange { start: 0, end: 6 },
                FoldRange { start: 2, end: 5 }
            ]
        );
    }

    #[test]
    fn numbers_are_copied_as_written() {
        // serde_json would print -1500.0.
        assert_eq!(pretty("[-1.5e3]").unwrap().text, "[\n  -1.5e3\n]");
    }

    #[test]
    fn errors_name_the_position() {
        assert_eq!(error_at(r#"{"a":1}"#), None);
        let e = error_at("{\n  \"a\": 1,\n  \"b\" 2\n}").unwrap();
        assert!(e.starts_with("line 3 col 7: "), "{e}");
        assert!(pretty("{nope}").is_none());
    }
}
