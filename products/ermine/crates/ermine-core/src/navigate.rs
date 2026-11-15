//! URL arithmetic for `navigate increment`/`decrement` (`url.incdec_segments`) and for
//! `yank` (`url.yank_ignored_parameters`), ported from qutebrowser's `urlutils`.

/// The URL parts `url.incdec_segments` names, searched last to first.
const SEGMENTS: &[&str] = &["host", "port", "path", "query", "anchor"];

/// The last number in `s` that is not part of a percent escape (`%20`, `%2F`):
/// `(start, end)` byte offsets of its digits.
fn last_number(s: &str) -> Option<(usize, usize)> {
    let b = s.as_bytes();
    let mut end = b.len();
    while end > 0 {
        if !b[end - 1].is_ascii_digit() {
            end -= 1;
            continue;
        }
        let mut start = end;
        while start > 0 && b[start - 1].is_ascii_digit() {
            start -= 1;
        }
        let escaped = (start >= 1 && b[start - 1] == b'%') || (start >= 2 && b[start - 2] == b'%');
        if !escaped {
            return Some((start, end));
        }
        end = start;
    }
    None
}

/// Add `delta` to the last number in `s`, keeping its zero padding (`007` -> `008`,
/// `009` -> `010`, `010` -> `009`). `None` when there is no number; `Err` when a decrement
/// would go below zero.
fn step(s: &str, delta: i64) -> Option<Result<String, String>> {
    let (start, end) = last_number(s)?;
    let digits = &s[start..end];
    // qutebrowser's `(0*)(\d+)`: the zeros, then at least one digit.
    let zeros = digits.len() - digits.trim_start_matches('0').len();
    let zeros = zeros.min(digits.len() - 1);
    let number = &digits[zeros..];
    let Ok(value) = number.parse::<i64>() else {
        return Some(Err(format!("Number too large in URL: {digits}")));
    };
    if value + delta < 0 {
        return Some(Err(format!("Can't decrement {value} by {}!", -delta)));
    }
    let new = (value + delta).to_string();
    let mut pad = "0".repeat(zeros);
    if zeros > 0 {
        if number.len() < new.len() {
            pad.pop();
        } else if number.len() > new.len() {
            pad.push('0');
        }
    }
    Some(Ok(format!("{}{pad}{new}{}", &s[..start], &s[end..])))
}

/// `navigate increment`/`decrement`: the last number in the last of `segments` (host,
/// port, path, query, anchor) that has one, changed by `count`.
pub fn incdec(
    url: &str,
    increment: bool,
    count: i64,
    segments: &[String],
) -> Result<String, String> {
    let mut u = url::Url::parse(url).map_err(|_| "Current URL is invalid!".to_string())?;
    if let Some(unknown) = segments.iter().find(|s| !SEGMENTS.contains(&s.as_str())) {
        return Err(format!("Invalid segment: {unknown}"));
    }
    let delta = if increment { count } else { -count };
    for seg in SEGMENTS.iter().rev() {
        if !segments.iter().any(|s| s == seg) {
            continue;
        }
        let current = match *seg {
            "host" => u.host_str().map(str::to_string),
            "port" => u.port().map(|p| p.to_string()),
            "path" => Some(u.path().to_string()),
            "query" => u.query().map(str::to_string),
            _ => u.fragment().map(str::to_string),
        };
        let Some(changed) = current.as_deref().and_then(|c| step(c, delta)) else {
            continue;
        };
        let changed = changed?;
        let ok = match *seg {
            "host" => u.set_host(Some(&changed)).is_ok(),
            "port" => changed
                .parse::<u16>()
                .ok()
                .is_some_and(|p| u.set_port(Some(p)).is_ok()),
            "path" => {
                u.set_path(&changed);
                true
            }
            "query" => {
                u.set_query(Some(&changed));
                true
            }
            _ => {
                u.set_fragment(Some(&changed));
                true
            }
        };
        if !ok {
            return Err(format!("Invalid URL after changing the {seg}: {changed}"));
        }
        return Ok(u.to_string());
    }
    Err("No number found in URL!".into())
}

/// `url` without the query parameters named in `ignored` (`url.yank_ignored_parameters`:
/// `utm_source`, `ref`, ...); the query goes away when nothing is left. Unparsable URLs
/// come back as they are.
pub fn strip_query_params(url: &str, ignored: &[String]) -> String {
    let Ok(mut u) = url::Url::parse(url) else {
        return url.to_string();
    };
    if u.query().is_none() || ignored.is_empty() {
        return url.to_string();
    }
    let kept: Vec<(String, String)> = u
        .query_pairs()
        .filter(|(k, _)| !ignored.iter().any(|i| i == k))
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    if kept.len() == u.query_pairs().count() {
        return url.to_string();
    }
    if kept.is_empty() {
        u.set_query(None);
    } else {
        u.query_pairs_mut().clear().extend_pairs(kept);
    }
    u.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segs(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn increments_the_last_number_of_the_last_segment() {
        let pq = segs(&["path", "query"]);
        let inc = |u: &str, n| incdec(u, true, n, &pq);
        let dec = |u: &str, n| incdec(u, false, n, &pq);
        assert_eq!(
            inc("http://e.com/page/4", 1).unwrap(),
            "http://e.com/page/5"
        );
        assert_eq!(
            inc("http://e.com/2/x?p=4", 1).unwrap(),
            "http://e.com/2/x?p=5"
        );
        assert_eq!(
            inc("http://e.com/2/x?p=a", 3).unwrap(),
            "http://e.com/5/x?p=a"
        );
        assert_eq!(dec("http://e.com/p/10", 1).unwrap(), "http://e.com/p/9");
        assert_eq!(
            dec("http://e.com/p/1", 2),
            Err("Can't decrement 1 by 2!".to_string())
        );
        assert_eq!(
            inc("http://e.com/a/b", 1),
            Err("No number found in URL!".to_string())
        );
        // The host and port are left alone unless named.
        assert_eq!(
            inc("http://e2.com:8080/x", 1),
            Err("No number found in URL!".to_string())
        );
        assert_eq!(
            incdec("http://e.com:8080/x", true, 1, &segs(&["port"])).unwrap(),
            "http://e.com:8081/x"
        );
        assert_eq!(
            incdec("http://e.com/x#s3", true, 1, &segs(&["path", "anchor"])).unwrap(),
            "http://e.com/x#s4"
        );
        assert!(incdec("http://e.com/1", true, 1, &segs(&["nope"])).is_err());
    }

    #[test]
    fn zero_padding_and_percent_escapes() {
        let p = segs(&["path"]);
        let inc = |u: &str| incdec(u, true, 1, &p).unwrap();
        let dec = |u: &str| incdec(u, false, 1, &p).unwrap();
        assert_eq!(inc("http://e.com/007"), "http://e.com/008");
        assert_eq!(inc("http://e.com/009"), "http://e.com/010");
        assert_eq!(dec("http://e.com/010"), "http://e.com/009");
        assert_eq!(inc("http://e.com/0"), "http://e.com/1");
        assert_eq!(inc("http://e.com/99"), "http://e.com/100");
        // `%20` is a space, not a number; the 3 before it is.
        assert_eq!(inc("http://e.com/a3%20b"), "http://e.com/a4%20b");
        assert_eq!(
            incdec("http://e.com/a%20b", true, 1, &p),
            Err("No number found in URL!".to_string())
        );
        assert_eq!(inc("http://e.com/%2F10"), "http://e.com/%2F11");
    }

    #[test]
    fn strips_tracking_parameters() {
        let ignored = segs(&["utm_source", "ref"]);
        assert_eq!(
            strip_query_params("https://e.com/a?id=3&utm_source=x&ref=y", &ignored),
            "https://e.com/a?id=3"
        );
        assert_eq!(
            strip_query_params("https://e.com/a?utm_source=x#top", &ignored),
            "https://e.com/a#top"
        );
        assert_eq!(
            strip_query_params("https://e.com/a?id=a%20b", &ignored),
            "https://e.com/a?id=a%20b",
            "nothing to strip: the URL is left exactly as it was"
        );
        assert_eq!(strip_query_params("not a url", &ignored), "not a url");
    }
}
