// Secret redaction for text leaving the machine.
//
// The sidecar sends the origin pane's last 40 lines with every turn, and
// a pane is where people `cat .env`, `env | grep TOKEN`, curl with an
// Authorization header or page through a private key. For a provider on
// this machine (Ollama on localhost) that's fine; for one across the
// network it means a secret on screen is uploaded with an unrelated
// question. `redact` blanks what looks like a credential before such a
// request is built, and says how many it blanked so the REPL can tell
// the user why the model can't see something.
//
// The rules lean towards leaving text alone: a missed secret in prose is
// acceptable, rewriting ordinary code or build output on every turn is
// not (the model would answer questions about text it never saw). Token
// formats with a distinctive prefix are always blanked; `NAME=value`
// assignments are blanked by the name, with stricter checks on the value
// where the name or the syntax is ambiguous.

use regex::{Captures, Regex};
use std::sync::LazyLock;

/// What every blanked secret becomes.
pub const REDACTED: &str = "[redacted]";

/// `-----BEGIN … PRIVATE KEY-----` up to its END line, or to the end of
/// the text when the 40-line window (or a pager) cut the END off.
static PEM_BLOCK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?s)-----BEGIN[A-Z0-9 ]*PRIVATE KEY[A-Z ]*-----.*?(?:-----END[A-Z0-9 ]*PRIVATE KEY[A-Z ]*-----|\z)",
    )
    .unwrap()
});

/// The other cut: the window starts mid-key, so there is an END line and
/// the base64 lines above it but no BEGIN.
static PEM_TAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?m)(?:^[ \t]*[A-Za-z0-9+/=]{16,}[ \t]*\r?\n)+[ \t]*-----END[A-Z0-9 ]*PRIVATE KEY[A-Z ]*-----",
    )
    .unwrap()
});

/// An `Authorization:` (or `Proxy-Authorization:`) header value, scheme
/// and all, up to the end of the line or a closing quote (`curl -H "…"`).
static AUTH_HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(\bauthorization["']?[ \t]*[:=][ \t]*["']?)([^\s"'](?:[^\r\n"']*[^\s"'])?)"#)
        .unwrap()
});

/// `Bearer <token>` outside a header. 16+ characters so "the bearer of
/// bad news" is left alone.
static BEARER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(bearer[ \t]+)([A-Za-z0-9\-._~+/]{16,}=*)").unwrap());

/// Token formats recognisable by their prefix alone: AWS access key ids,
/// GitHub, Slack, OpenAI / Anthropic (`sk-`, `sk-proj-`, `sk-ant-`), JWTs.
static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\b(?:",
        r"(?:AKIA|ASIA)[A-Z0-9]{16}\b",
        r"|gh[pousr]_[A-Za-z0-9]{20,}",
        r"|github_pat_[A-Za-z0-9_]{20,}",
        r"|xox[baprs]-[A-Za-z0-9-]{10,}",
        r"|eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}",
        r"|sk-[A-Za-z0-9_-]{20,}",
        r")",
    ))
    .unwrap()
});

/// `NAME=value`, `NAME = value`, `NAME: value`, `"NAME": "value"`, where
/// NAME mentions a credential word. Whether a match is blanked is decided
/// in `redact_assignment`; the regex only finds candidates. An unquoted
/// value can't start with `=`, `:` or `>` so `token == x`, `Token::new`
/// and `'key' => …` never reach it.
static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?P<name>\b[A-Za-z0-9_.-]*(?i:password|passwd|secret|api[_-]?key|token|key)[A-Za-z0-9_.-]*)",
        r#"(?P<sep>["']?[ \t]*=[ \t]*|["'][ \t]*:[ \t]*|:[ \t]*)"#,
        r#"(?P<val>"[^"\r\n]*"|'[^'\r\n]*'|[^\s"'`,;&=:>][^\s"'`,;&]*)"#,
    ))
    .unwrap()
});

/// Blank everything in `text` that looks like a secret. Returns the new
/// text and how many secrets were replaced with `[redacted]`. Running it
/// on its own output finds nothing more.
pub fn redact(text: &str) -> (String, usize) {
    let mut n = 0usize;
    let s = PEM_BLOCK.replace_all(text, |_: &Captures| {
        n += 1;
        REDACTED
    });
    let s = PEM_TAIL.replace_all(&s, |_: &Captures| {
        n += 1;
        REDACTED
    });
    let s = AUTH_HEADER.replace_all(&s, |c: &Captures| {
        if c[2].contains(REDACTED) || is_var_ref(c[2].rsplit(' ').next().unwrap_or("")) {
            return c[0].to_string();
        }
        n += 1;
        format!("{}{REDACTED}", &c[1])
    });
    let s = BEARER.replace_all(&s, |c: &Captures| {
        n += 1;
        format!("{}{REDACTED}", &c[1])
    });
    let s = TOKEN.replace_all(&s, |c: &Captures| {
        let m = &c[0];
        // `sk-` alone also starts ordinary names (`sk-learn-extra-v2`);
        // a real key is random and mixes cases and digits.
        if let Some(body) = m.strip_prefix("sk-")
            && !(body.bytes().any(|b| b.is_ascii_uppercase())
                && body.bytes().any(|b| b.is_ascii_lowercase())
                && body.bytes().any(|b| b.is_ascii_digit()))
        {
            return m.to_string();
        }
        n += 1;
        REDACTED.to_string()
    });
    let s = ASSIGNMENT.replace_all(&s, |c: &Captures| match redact_assignment(c) {
        Some(r) => {
            n += 1;
            r
        }
        None => c[0].to_string(),
    });
    (s.into_owned(), n)
}

/// How sure a NAME is to hold a secret.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Strength {
    /// password, passwd, secret, api key, a `token` word: any value.
    Strong,
    /// a `key` word (`private_key`, `apiKeyId`, `SSH_KEY`): the value
    /// must look random too, since `primary_key: id` and `key: Enter`
    /// are everywhere.
    KeyOnly,
}

fn name_strength(name: &str) -> Option<Strength> {
    let lower = name.to_ascii_lowercase();
    let squashed: String = lower
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    if ["password", "passwd", "secret"]
        .iter()
        .any(|w| lower.contains(w))
        || squashed.contains("apikey")
    {
        return Some(Strength::Strong);
    }
    // `token` and `key` only as whole words of the name, so `max_tokens`,
    // `tokenizer`, `keymap`, `keyboard` and `monkey` don't count.
    let words = name_words(name);
    if words.iter().any(|w| w == "token") {
        Some(Strength::Strong)
    } else if words.iter().any(|w| w == "key") {
        Some(Strength::KeyOnly)
    } else {
        None
    }
}

/// `GITHUB_TOKEN` → [github, token]; `apiKeyId` → [api, key, id].
fn name_words(name: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;
    for ch in name.chars() {
        if !ch.is_ascii_alphanumeric() {
            if !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
            prev_lower = false;
            continue;
        }
        if ch.is_ascii_uppercase() && prev_lower && !cur.is_empty() {
            words.push(std::mem::take(&mut cur));
        }
        prev_lower = ch.is_ascii_lowercase() || ch.is_ascii_digit();
        cur.push(ch.to_ascii_lowercase());
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

/// The replacement for one `ASSIGNMENT` match, or `None` to keep it.
fn redact_assignment(c: &Captures) -> Option<String> {
    let name = &c["name"];
    let sep = &c["sep"];
    let raw = &c["val"];
    let strength = name_strength(name)?;
    let quote = raw
        .chars()
        .next()
        .filter(|q| (*q == '"' || *q == '\'') && raw.len() >= 2);
    let inner = match quote {
        Some(_) => &raw[1..raw.len() - 1],
        None => raw,
    };
    // Checked before the brackets come off: `[redacted]` and `${TOKEN}`
    // end in one.
    if inner.contains(REDACTED) || is_var_ref(inner) {
        return None;
    }
    let (value, trailer) = match quote {
        Some(_) => (inner, ""),
        // `f(password=hunter2)`: the closing bracket isn't the value.
        None => {
            let v = raw.trim_end_matches([')', ']', '}']);
            (v, &raw[v.len()..])
        }
    };
    if value.is_empty()
        || is_var_ref(value)
        // `api_key=api_key`, `token=token`: a keyword argument, not a value.
        || value.eq_ignore_ascii_case(name)
    {
        return None;
    }
    let blank = match (quote.is_some(), strength) {
        (true, Strength::Strong) => true,
        // A call (`token = tokens.next()`) is code, not a value.
        (false, _) if value.contains('(') => false,
        // Shell and .env syntax, `NAME=value` with nothing around the `=`:
        // whatever follows is the value.
        (false, Strength::Strong) if sep == "=" => true,
        // `token: String`, `secret = self.secret`, `key: Enter`: only a
        // value that looks generated.
        _ => looks_generated(value),
    };
    if !blank {
        return None;
    }
    let q = quote.map(String::from).unwrap_or_default();
    Some(format!("{name}{sep}{q}{REDACTED}{q}{trailer}"))
}

/// `$TOKEN`, `${TOKEN}`: a reference to a secret, safe to show and useful
/// to the model.
fn is_var_ref(v: &str) -> bool {
    let inner = match v.strip_prefix("${") {
        Some(r) => match r.strip_suffix('}') {
            Some(i) => i,
            None => return false,
        },
        None => match v.strip_prefix('$') {
            Some(i) => i,
            None => return false,
        },
    };
    !inner.is_empty() && inner.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Letters and digits, no spaces, not a path, not a type or expression:
/// what a password or key looks like and `String`, `&str`, `self.token`,
/// `Option<String>` or `~/.ssh/id_ed25519` don't.
fn looks_generated(v: &str) -> bool {
    v.len() >= 6
        && v.bytes().any(|b| b.is_ascii_digit())
        && v.bytes().any(|b| b.is_ascii_alphabetic())
        && !v.contains(char::is_whitespace)
        && !v.contains(['<', '>', '(', ')', '{', '}'])
        && !v.starts_with(['/', '~', '&', '*'])
        && !v.starts_with("./")
        && !v.starts_with("../")
}

/// `true` when `url` points at this machine: host `localhost`, any
/// `127.x` address or `::1`. Anything unparsable counts as remote, so a
/// typo in the config errs towards redacting.
pub fn is_local_url(url: &str) -> bool {
    let Ok(u) = reqwest::Url::parse(url) else {
        return false;
    };
    let Some(host) = u.host_str() else {
        return false;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let host = host.strip_suffix('.').unwrap_or(host);
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    host.parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.to_canonical().is_loopback())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Every secret below is fake, and each is assembled from pieces so
    // the source never holds a whole token for a scanner to flag.
    fn fake_aws_id() -> String {
        format!("{}{}", "AKIA", "ABCDEFGHIJKLMNOP")
    }
    fn fake_pem_body() -> String {
        // Not a key: a made-up base64 shape, 64 columns like a real one.
        "MIIEfakefakefakefakefakefakefakefakefakefakefakefakefakefakefak\n\
         ZmFrZWZha2VmYWtlZmFrZWZha2VmYWtlZmFrZWZha2VmYWtlZmFrZWZha2VmYW\n"
            .to_string()
    }
    fn begin(kind: &str) -> String {
        format!("-----{} {kind}PRIVATE KEY-----", "BEGIN")
    }
    fn end(kind: &str) -> String {
        format!("-----{} {kind}PRIVATE KEY-----", "END")
    }

    #[track_caller]
    fn redacts_to(input: &str, want: &str, count: usize) {
        let (got, n) = redact(input);
        assert_eq!(got, want, "input: {input:?}");
        assert_eq!(n, count, "count for {input:?}");
        // Idempotent: nothing left to find in the output.
        assert_eq!(redact(&got), (got.clone(), 0), "second pass on {got:?}");
    }

    #[track_caller]
    fn untouched(input: &str) {
        assert_eq!(redact(input), (input.to_string(), 0));
    }

    #[test]
    fn aws_access_key_ids() {
        let id = fake_aws_id();
        redacts_to(&format!("id {id} ok"), "id [redacted] ok", 1);
        let sts = format!("{}{}", "ASIA", "ZZZZZZZZZZZZZZZZ");
        redacts_to(&format!("({sts})"), "([redacted])", 1);
        // 19 characters after AKIA is not an access key id.
        untouched(&format!("{id}QRS"));
    }

    #[test]
    fn aws_secret_access_key_assignment() {
        let secret = format!("{}{}", "FAKEfakeFAKEfake0000/", "fakeFAKEfake0000fake");
        redacts_to(
            &format!("[default]\naws_secret_access_key = {secret}\nregion = eu-west-1"),
            "[default]\naws_secret_access_key = [redacted]\nregion = eu-west-1",
            1,
        );
        redacts_to(
            &format!("AWS_SECRET_ACCESS_KEY={secret}"),
            "AWS_SECRET_ACCESS_KEY=[redacted]",
            1,
        );
    }

    #[test]
    fn private_key_blocks() {
        let body = fake_pem_body();
        let whole = format!(
            "$ cat id_rsa\n{}\n{body}{}\n$ ls",
            begin("RSA "),
            end("RSA ")
        );
        redacts_to(&whole, "$ cat id_rsa\n[redacted]\n$ ls", 1);
        let pkcs8 = format!("{}\n{body}{}", begin(""), end(""));
        redacts_to(&pkcs8, "[redacted]", 1);
        // A pager showing the top half: no END line, so to the end.
        let cut = format!("$ less key\n{}\n{body}", begin("OPENSSH "));
        redacts_to(&cut, "$ less key\n[redacted]", 1);
        // The 40-line window starting mid-key: END and the lines above it.
        let tail = format!("{body}{}\n$ ls", end("EC "));
        redacts_to(&tail, "[redacted]\n$ ls", 1);
        // Two blocks, two secrets.
        redacts_to(&format!("{pkcs8}\n{pkcs8}"), "[redacted]\n[redacted]", 2);
    }

    #[test]
    fn authorization_and_bearer() {
        let tok = format!("{}{}", "fakeTOKEN0000", "fakeTOKEN0000");
        redacts_to(
            &format!("curl -H \"Authorization: Bearer {tok}\" https://example.test"),
            "curl -H \"Authorization: [redacted]\" https://example.test",
            1,
        );
        redacts_to(
            &format!("> authorization: Basic {tok}\n> accept: */*"),
            "> authorization: [redacted]\n> accept: */*",
            1,
        );
        redacts_to(
            &format!("{{\"Authorization\": \"token {tok}\"}}"),
            "{\"Authorization\": \"[redacted]\"}",
            1,
        );
        redacts_to(
            &format!("using bearer {tok} now"),
            "using bearer [redacted] now",
            1,
        );
        // A reference to a variable isn't a secret.
        untouched("curl -H \"Authorization: Bearer $GITHUB_TOKEN\" https://example.test");
        untouched("he was the bearer of bad news");
    }

    #[test]
    fn prefixed_tokens() {
        let x36 = "x".repeat(36);
        for prefix in ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"] {
            redacts_to(&format!("t={prefix}{x36};"), "t=[redacted];", 1);
        }
        redacts_to(
            &format!("{}{}", "github_pat_", "11FAKE0000_fakefakefakefakefake"),
            "[redacted]",
            1,
        );
        for prefix in ["xoxb-", "xoxp-", "xoxa-"] {
            redacts_to(
                &format!("slack {prefix}0000-fake-FAKE"),
                "slack [redacted]",
                1,
            );
        }
        let body = "FAKEfake0000FAKEfake0000";
        for prefix in ["sk-", "sk-proj-", "sk-ant-api03-"] {
            redacts_to(&format!("key {prefix}{body} end"), "key [redacted] end", 1);
        }
        let jwt = format!(
            "{}.{}.{}",
            "eyJhbGciOiJub25lIn0", "eyJzdWIiOiJmYWtlIn0", "ZmFrZXNpZ25hdHVyZQ"
        );
        redacts_to(&format!("jwt: {jwt}"), "jwt: [redacted]", 1);
        // `sk-` names that aren't keys stay.
        untouched("pip install sk-learn-extra-plugins-v2");
        untouched("eyJ is how base64 JSON starts");
    }

    #[test]
    fn credential_assignments() {
        redacts_to("GITHUB_TOKEN=abc123def456", "GITHUB_TOKEN=[redacted]", 1);
        redacts_to(
            "export PGPASSWORD=letmein",
            "export PGPASSWORD=[redacted]",
            1,
        );
        redacts_to(
            "export DB_PASSWORD=\"two words\"",
            "export DB_PASSWORD=\"[redacted]\"",
            1,
        );
        redacts_to("API_KEY='hunter2'", "API_KEY='[redacted]'", 1);
        redacts_to(
            "  \"api_key\": \"fakefake\",",
            "  \"api_key\": \"[redacted]\",",
            1,
        );
        redacts_to("password: hunter2", "password: [redacted]", 1);
        redacts_to("X-Api-Key: fake0000", "X-Api-Key: [redacted]", 1);
        redacts_to(
            "psql --password=hunter2 db",
            "psql --password=[redacted] db",
            1,
        );
        redacts_to(
            "https://x.test/cb?code=1&access_token=fake0000&x=1",
            "https://x.test/cb?code=1&access_token=[redacted]&x=1",
            1,
        );
        redacts_to(
            "connect(password=fake0000)",
            "connect(password=[redacted])",
            1,
        );
        redacts_to(
            "private_key = \"fake0000fake\"",
            "private_key = \"[redacted]\"",
            1,
        );
        redacts_to("SSH_KEY=fake0000fake", "SSH_KEY=[redacted]", 1);
        // A literal token inside an assignment counts once.
        redacts_to(
            &format!("GH_TOKEN=ghp_{}", "x".repeat(36)),
            "GH_TOKEN=[redacted]",
            1,
        );
    }

    #[test]
    fn assignments_left_alone() {
        // Empty values, references, keyword arguments.
        untouched("PASSWORD=");
        untouched("password: ");
        untouched("export TOKEN=$GITHUB_TOKEN");
        untouched("TOKEN=\"${GITHUB_TOKEN}\"");
        untouched("client = Client(api_key=api_key, token=token)");
        // Code: types, expressions, comparisons, paths.
        untouched("pub fn new(token: String, secret: &str) -> Self {");
        untouched("    api_key: Option<String>,");
        untouched("let token = tokens.next();");
        untouched("if token == \"\" { return; }");
        untouched("let t = Token::new(kind);");
        untouched("    secret = self.secret");
        untouched("max_tokens = 1024");
        untouched("SSH_KEY_PATH=~/.ssh/id_ed25519");
        // `key` words that aren't credentials.
        untouched("keymap = \"zellij\"");
        untouched("primary_key: id");
        untouched("sort_keys=True, keyboard=us, monkey=banana");
    }

    #[test]
    fn prose_with_key_is_unchanged() {
        untouched("To continue, press the key: Enter. Any key works.");
        untouched("The key: press enter, then the token: wait for it.");
        untouched("Your public key has been saved in /Users/me/.ssh/id_ed25519.pub");
        untouched("The key fingerprint is SHA256:fakefakefakefakefakefakefake.");
        untouched("fix token: handle expiry after v2 migration");
    }

    #[test]
    fn ordinary_shell_output_is_unchanged() {
        untouched(
            "$ ls -la\n\
             total 48\n\
             drwx------   8 me  staff   256 Nov  5 16:07 .\n\
             -rw-------   1 me  staff  1679 Nov  5 16:07 id_rsa\n\
             -rw-r--r--   1 me  staff   402 Nov  5 16:07 id_rsa.pub\n\
             -rw-r--r--   1 me  staff   120 Nov  5 16:07 secrets.toml\n\
             drwxr-xr-x   3 me  staff    96 Nov  5 16:07 token-cache\n",
        );
        untouched(
            "$ cargo build --release\n\
             \x20  Compiling secret-service v4.0.0\n\
             \x20  Compiling ply-ai v2.9.0 (/Users/me/plyterm/crates/ply-ai)\n\
             warning: unused variable: `token`\n\
             \x20 --> crates/ply-ai/src/lib.rs:42:9\n\
             error[E0425]: cannot find value `api_key` in this scope\n\
             \x20   Finished `release` profile [optimized] target(s) in 1m 02s\n",
        );
        untouched(
            "$ git log --oneline -3\n\
             54ca3ff release: v2.9.0\n\
             231f54e security: owner-only modes for ~/.ply, and an egress inventory\n\
             87bc052 deps: cargo update, and a cargo audit release gate\n\
             commit 54ca3ff0a1b2c3d4e5f60718293a4b5c6d7e8f90\n\
             Author: Someone <someone@example.test>\n\
             Date:   Thu Nov 5 16:07:00 2026 +0000\n",
        );
        untouched("$ ssh-keygen -t ed25519 -C me@example.test\nThe key's randomart image is:");
    }

    #[test]
    fn counts_every_secret() {
        let text = format!(
            "export GITHUB_TOKEN=ghp_{x}\nAWS id {id}\npassword: hunter2\nall fine here",
            x = "x".repeat(36),
            id = fake_aws_id(),
        );
        let (out, n) = redact(&text);
        assert_eq!(n, 3);
        assert_eq!(
            out,
            "export GITHUB_TOKEN=[redacted]\nAWS id [redacted]\npassword: [redacted]\nall fine here"
        );
    }

    #[test]
    fn local_urls() {
        for url in [
            "http://localhost:11434",
            "http://LOCALHOST:11434/api",
            "http://127.0.0.1:11435",
            "http://127.1.2.3",
            "http://[::1]:11434",
            "http://[::ffff:127.0.0.1]:8080",
        ] {
            assert!(is_local_url(url), "{url} should be local");
        }
        for url in [
            "https://api.anthropic.com",
            "https://api.openai.com/v1",
            "https://api.githubcopilot.com",
            "http://192.168.1.20:11434",
            "http://10.0.0.5:11434",
            "http://localhost.example.com",
            "http://127.0.0.1.example.com",
            "localhost:11434",
            "not a url",
        ] {
            assert!(!is_local_url(url), "{url} should be remote");
        }
    }

    #[test]
    fn name_words_split_on_case_and_separators() {
        assert_eq!(name_words("GITHUB_TOKEN"), ["github", "token"]);
        assert_eq!(name_words("apiKeyId"), ["api", "key", "id"]);
        assert_eq!(name_words("x-auth-token"), ["x", "auth", "token"]);
        assert_eq!(name_words("max_tokens"), ["max", "tokens"]);
        assert_eq!(name_strength("keymap"), None);
        assert_eq!(name_strength("PGPASSWORD"), Some(Strength::Strong));
        assert_eq!(name_strength("x-api-key"), Some(Strength::Strong));
        assert_eq!(name_strength("primary_key"), Some(Strength::KeyOnly));
    }
}
