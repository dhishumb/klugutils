//! Dynamic variables: `{{$uuid}}` and friends, a fresh value per
//! occurrence, evaluated once per send (on the worker, after the
//! pre-request scripts) over the request and the profile values, so a
//! profile var may hold one too.
//!
//! | var | value |
//! | --- | --- |
//! | `$timestamp` | Unix seconds |
//! | `$isoTimestamp` | `2026-10-05T12:34:56.789Z` (UTC) |
//! | `$uuid` / `$guid` / `$randomUUID` | a v4 UUID |
//! | `$randomInt` / `$randomInt(min,max)` | 0..=1000 / min..=max |
//! | `$randomString(n)` | n letters and digits (10 without `n`) |
//! | `$randomEmail` | `<word><n>@example.com` |
//! | `$randomName` | `First Last` |
//!
//! An unknown `{{$name}}` stays as it is.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::WorkingState;

/// A small SplitMix64: seeded from the clock and a counter, so two values
/// in a row always differ. Test data, not cryptography.
fn next_u64() -> u64 {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut z = t ^ n.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03;
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn uuid_v4() -> String {
    let (a, b) = (next_u64(), next_u64());
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&a.to_le_bytes());
    bytes[8..].copy_from_slice(&b.to_le_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let h: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

fn random_int(lo: i64, hi: i64) -> i64 {
    let (lo, hi) = if lo <= hi { (lo, hi) } else { (hi, lo) };
    let span = (hi - lo) as u64 + 1;
    lo + (next_u64() % span) as i64
}

fn random_string(n: usize) -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    (0..n)
        .map(|_| CHARS[(next_u64() % CHARS.len() as u64) as usize] as char)
        .collect()
}

const FIRST: &[&str] = &[
    "Ada", "Alan", "Grace", "Linus", "Barbara", "Dennis", "Margaret", "Ken", "Frances", "Edsger",
];
const LAST: &[&str] = &[
    "Lovelace", "Turing", "Hopper", "Torvalds", "Liskov", "Ritchie", "Hamilton", "Thompson",
    "Allen", "Dijkstra",
];

fn pick(list: &[&'static str]) -> &'static str {
    list[(next_u64() % list.len() as u64) as usize]
}

/// `(year, month, day)` of a day count since 1970-01-01.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn iso_now() -> String {
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = d.as_secs() as i64;
    let (y, m, day) = civil_from_days(secs.div_euclid(86_400));
    let rem = secs.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60,
        d.subsec_millis()
    )
}

/// One dynamic var's value (`name` without `$`, `args` inside `(...)`).
fn value(name: &str, args: Option<&str>) -> Option<String> {
    let nums: Vec<i64> = args
        .unwrap_or("")
        .split(',')
        .filter_map(|a| a.trim().parse().ok())
        .collect();
    Some(match (name, nums.as_slice()) {
        ("timestamp", _) => std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
            .to_string(),
        ("isoTimestamp", _) => iso_now(),
        ("uuid" | "guid" | "randomUUID", _) => uuid_v4(),
        ("randomInt", [lo, hi]) => random_int(*lo, *hi).to_string(),
        ("randomInt", _) => random_int(0, 1000).to_string(),
        ("randomString", [n]) => random_string((*n).clamp(0, 4096) as usize),
        ("randomString", _) => random_string(10),
        ("randomEmail", _) => format!(
            "{}{}@example.com",
            pick(FIRST).to_ascii_lowercase(),
            random_int(1, 9999)
        ),
        ("randomName", _) => format!("{} {}", pick(FIRST), pick(LAST)),
        _ => return None,
    })
}

/// `text` with every known `{{$name}}` / `{{$name(args)}}` replaced.
pub(crate) fn expand(text: &str) -> String {
    if !text.contains("{{$") {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("{{$") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 3..];
        let Some(end) = after.find("}}") else {
            out.push_str(&rest[i..]);
            return out;
        };
        let inner = after[..end].trim();
        let (name, args) = match inner.split_once('(') {
            Some((n, a)) => (n.trim(), a.strip_suffix(')')),
            None => (inner, None),
        };
        match value(name, args) {
            Some(v) => out.push_str(&v),
            None => out.push_str(&rest[i..i + 3 + end + 2]),
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

fn expand_in(s: &mut String) {
    if s.contains("{{$") {
        *s = expand(s);
    }
}

/// Expand every dynamic var a send puts on the wire, and in the profile
/// values `{{KEY}}` resolves to.
pub(crate) fn expand_send(state: &mut WorkingState, vars: &mut BTreeMap<String, String>) {
    for v in vars.values_mut() {
        expand_in(v);
    }
    expand_in(&mut state.url);
    expand_in(&mut state.body);
    expand_in(&mut state.body_variables);
    expand_in(&mut state.body_content_type);
    for p in state
        .headers
        .iter_mut()
        .chain(state.params.iter_mut())
        .chain(state.body_form.iter_mut())
    {
        expand_in(&mut p.key);
        expand_in(&mut p.value);
    }
    for m in &mut state.body_multipart {
        expand_in(&mut m.name);
        expand_in(&mut m.value);
    }
    let a = &mut state.auth;
    for s in [
        &mut a.bearer_token,
        &mut a.basic_username,
        &mut a.basic_password,
        &mut a.api_key_name,
        &mut a.api_key_value,
    ] {
        expand_in(s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_uuid(s: &str) -> bool {
        let parts: Vec<&str> = s.split('-').collect();
        parts.iter().map(|p| p.len()).collect::<Vec<_>>() == [8, 4, 4, 4, 12]
            && s.chars().all(|c| c == '-' || c.is_ascii_hexdigit())
            && parts[2].starts_with('4')
            && matches!(parts[3].chars().next(), Some('8' | '9' | 'a' | 'b'))
    }

    /// Plan test 5: each helper's shape; two sends differ; ranges hold.
    #[test]
    fn each_helper_produces_its_shape() {
        let ts: u64 = expand("{{$timestamp}}").parse().unwrap();
        assert!(ts > 1_700_000_000);
        let iso = expand("{{$isoTimestamp}}");
        assert_eq!(iso.len(), 24, "{iso}");
        assert!(
            iso.ends_with('Z') && &iso[4..5] == "-" && &iso[10..11] == "T",
            "{iso}"
        );
        for v in ["{{$uuid}}", "{{$guid}}", "{{$randomUUID}}"] {
            let u = expand(v);
            assert!(is_uuid(&u), "{v} -> {u}");
        }
        assert_ne!(expand("{{$uuid}}"), expand("{{$uuid}}"));
        for _ in 0..500 {
            let n: i64 = expand("{{$randomInt(1,6)}}").parse().unwrap();
            assert!((1..=6).contains(&n), "{n}");
        }
        let n: i64 = expand("{{$randomInt}}").parse().unwrap();
        assert!((0..=1000).contains(&n));
        let s = expand("{{$randomString(12)}}");
        assert_eq!(s.len(), 12);
        assert!(s.chars().all(|c| c.is_ascii_alphanumeric()));
        assert_eq!(expand("{{$randomString}}").len(), 10);
        let e = expand("{{$randomEmail}}");
        assert!(e.ends_with("@example.com") && e.len() > 13, "{e}");
        let name = expand("{{$randomName}}");
        assert_eq!(name.split(' ').count(), 2, "{name}");
        // Unknown and plain vars stay; text around is kept.
        assert_eq!(expand("a {{$nope}} {{base}} b"), "a {{$nope}} {{base}} b");
        assert!(expand("id={{ $uuid }}&x=1").ends_with("&x=1"));
        assert_eq!(expand("{{$uuid"), "{{$uuid");
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_731), (2026, 10, 5));
    }

    #[test]
    fn a_send_expands_the_request_and_the_profile_values() {
        let mut st = WorkingState {
            method: "POST".into(),
            url: "http://x/{{$randomInt(7,7)}}".into(),
            headers: vec![crate::KvPair {
                key: "X-Id".into(),
                value: "{{$uuid}}".into(),
                enabled: true,
                secret: false,
            }],
            params: Vec::new(),
            body: "{\"id\":\"{{$guid}}\"}".into(),
            body_kind: crate::BodyKind::Json,
            body_content_type: String::new(),
            body_variables: String::new(),
            body_form: Vec::new(),
            body_multipart: Vec::new(),
            auth: crate::Auth::default(),
        };
        let mut vars: BTreeMap<String, String> =
            [("rid".to_string(), "{{$randomInt(3,3)}}".to_string())]
                .into_iter()
                .collect();
        expand_send(&mut st, &mut vars);
        assert_eq!(st.url, "http://x/7");
        assert!(is_uuid(&st.headers[0].value));
        assert!(!st.body.contains("{{"));
        assert_eq!(vars["rid"], "3");
    }
}
