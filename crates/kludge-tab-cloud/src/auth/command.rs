//! `CLOUD_LOGIN_CMD`: the account login as an AWS **credential
//! process**. The profile names a command; kludge fills its
//! placeholders from the profile, runs it through `sh -c` on a worker
//! (the profile's `env` part exported, a 60 s timeout) and reads the
//! temporary credentials from its stdout:
//!
//! ```json
//! {"Version":1,"AccessKeyId":"ASIA...","SecretAccessKey":"...",
//!  "SessionToken":"...","Expiration":"2026-09-30T14:00:00Z"}
//! ```
//!
//! Lowercase / `aws_access_key_id`-style keys and the
//! `aws sts assume-role` shape (`{"Credentials": {...}}`) are accepted
//! too; no `Expiration` means `CLOUD_TOKEN_TTL_MIN` (default 55) minutes
//! from now. Stdout is never shown or logged (it holds the secret);
//! stderr is the error a failure shows, with the password masked.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use super::account_login::TokenExchange;
use super::{AuthError, BoxFut, Clock, CloudEnv, CredKind, Creds, sigv4};

/// How long the login command may run.
pub const LOGIN_TIMEOUT: Duration = Duration::from_secs(60);
/// Minutes the credentials are trusted when the command prints no
/// `Expiration` (overridden by `CLOUD_TOKEN_TTL_MIN`).
pub const DEFAULT_TTL_MIN: u64 = 55;
/// The profile key holding the command template.
pub const LOGIN_CMD: &str = "CLOUD_LOGIN_CMD";

/// The template's placeholders and the profile keys that fill them.
pub const PLACEHOLDERS: &[(&str, &str)] = &[
    ("{user}", "CLOUD_USER"),
    ("{password}", "CLOUD_PASSWORD"),
    ("{region}", "AWS_REGION"),
    ("{role}", "CLOUD_ROLE"),
    ("{account}", "CLOUD_ACCOUNT"),
];

const INPUTS: &[&str] = &[
    LOGIN_CMD,
    "CLOUD_USER",
    "CLOUD_PASSWORD",
    "AWS_REGION",
    "AWS_DEFAULT_REGION",
    "CLOUD_ROLE",
    "CLOUD_ACCOUNT",
    "CLOUD_TOKEN_TTL_MIN",
];

/// Most of stderr a failure shows.
const STDERR_CAP: usize = 600;

/// Runs `CLOUD_LOGIN_CMD` and parses the credential-process JSON.
pub struct CommandExchange {
    timeout: Duration,
    clock: Clock,
    /// Where the command runs (the session's cwd; `None` = inherit).
    cwd: Option<PathBuf>,
}

impl Default for CommandExchange {
    fn default() -> Self {
        Self::new()
    }
}

impl CommandExchange {
    /// The 60 s timeout, the system clock.
    pub fn new() -> Self {
        Self::with(LOGIN_TIMEOUT, Arc::new(SystemTime::now))
    }

    /// A custom timeout and clock (tests).
    pub fn with(timeout: Duration, clock: Clock) -> Self {
        Self {
            timeout,
            clock,
            cwd: None,
        }
    }

    /// Run the command in `cwd` (under the daemon: the session's, never
    /// the server's).
    pub fn in_dir(mut self, cwd: PathBuf) -> Self {
        self.cwd = Some(cwd);
        self
    }
}

/// The value a placeholder's key has in `env` (`AWS_REGION` falls back
/// to `AWS_DEFAULT_REGION`, as everywhere).
fn value<'e>(env: &'e CloudEnv, key: &str) -> Option<&'e str> {
    if key == "AWS_REGION" {
        env.region()
    } else {
        env.get(key)
    }
}

/// `v` as one single-quoted shell word.
pub fn shell_quote(v: &str) -> String {
    format!("'{}'", v.replace('\'', r"'\''"))
}

/// Fill `template`'s placeholders from `env`, each value shell-quoted.
/// One left-to-right pass, so a value that contains `{role}` is not
/// expanded again. A placeholder whose key is unset is an error naming
/// the key; text in braces that isn't a placeholder stays as it is.
///
/// `{password}` is the exception: it becomes `"$CLOUD_PASSWORD"` (the
/// variable the login's environment carries), so the password is never
/// in `sh`'s argv, where any process of the machine could read it.
pub fn expand(template: &str, env: &CloudEnv) -> Result<String, AuthError> {
    let mut out = String::with_capacity(template.len() + 32);
    let mut missing: Vec<&str> = Vec::new();
    let mut rest = template;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        match PLACEHOLDERS.iter().find(|(p, _)| tail.starts_with(p)) {
            Some((p, key)) => {
                let mut after = &tail[p.len()..];
                match value(env, key) {
                    Some(_) if *key == "CLOUD_PASSWORD" => {
                        // A template that quotes the placeholder itself
                        // ('{password}' or "{password}", which worked when
                        // the value was spliced in) keeps working: the
                        // quotes are absorbed, not nested.
                        if let Some(q) = out.chars().last().filter(|c| *c == '\'' || *c == '"')
                            && after.starts_with(q)
                        {
                            out.pop();
                            after = &after[1..];
                        }
                        out.push_str("\"$CLOUD_PASSWORD\"")
                    }
                    Some(v) => out.push_str(&shell_quote(v)),
                    None => {
                        if !missing.contains(key) {
                            missing.push(key);
                        }
                    }
                }
                rest = after;
            }
            None => {
                out.push('{');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    if missing.is_empty() {
        Ok(out)
    } else {
        Err(AuthError::NotConfigured(format!(
            "set {} in the profile ({LOGIN_CMD} uses it)",
            missing.join(", ")
        )))
    }
}

/// The trusted lifetime when no `Expiration` is printed.
pub(crate) fn ttl(env: &CloudEnv) -> Result<Duration, AuthError> {
    match env.get("CLOUD_TOKEN_TTL_MIN") {
        None => Ok(Duration::from_secs(DEFAULT_TTL_MIN * 60)),
        Some(v) => v
            .parse::<u64>()
            .ok()
            .filter(|m| *m > 0)
            .map(|m| Duration::from_secs(m * 60))
            .ok_or_else(|| {
                AuthError::NotConfigured(
                    "CLOUD_TOKEN_TTL_MIN must be a whole number of minutes".into(),
                )
            }),
    }
}

/// `text` with every occurrence of `secret` masked.
fn redact(text: &str, secret: Option<&str>) -> String {
    match secret {
        Some(s) if !s.is_empty() => text.replace(s, "***"),
        _ => text.to_string(),
    }
}

/// Stderr as one line for the status row: trimmed, lines joined with
/// ` | `, the tail kept when long.
fn stderr_line(raw: &[u8], secret: Option<&str>) -> String {
    let text = redact(&String::from_utf8_lossy(raw), secret);
    let joined = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" | ");
    if joined.len() <= STDERR_CAP {
        return joined;
    }
    let mut cut = joined.len() - STDERR_CAP;
    while !joined.is_char_boundary(cut) {
        cut += 1;
    }
    format!("...{}", &joined[cut..])
}

/// Read `pipe` to its end into `buf`, chunk by chunk: what was read stays
/// in `buf` when the read is dropped (a timeout).
async fn drain<R: tokio::io::AsyncRead + Unpin>(pipe: Option<R>, buf: &mut Vec<u8>) {
    use tokio::io::AsyncReadExt;
    let Some(mut pipe) = pipe else {
        return;
    };
    let mut chunk = [0u8; 4096];
    while let Ok(n) = pipe.read(&mut chunk).await {
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

/// The credentials a credential process printed.
#[derive(Clone, PartialEq, Eq)]
pub struct Printed {
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: Option<String>,
    /// `None` = the output had no `Expiration`.
    pub expiration: Option<SystemTime>,
}

/// `AccessKeyId`, `accessKeyId`, `aws_access_key_id`, `AWS_ACCESS_KEY_ID`
/// all become `accesskeyid`.
fn norm(k: &str) -> String {
    let k = k.to_ascii_lowercase().replace(['_', '-'], "");
    k.strip_prefix("aws").map(str::to_string).unwrap_or(k)
}

/// Parse a credential process's stdout. Errors name the missing field
/// and never quote the output.
pub fn parse_output(stdout: &[u8]) -> Result<Printed, String> {
    let v: Value = serde_json::from_slice(stdout).map_err(|_| {
        "login command printed no JSON object on stdout (output not shown)".to_string()
    })?;
    let Value::Object(top) = v else {
        return Err("login command output is not a JSON object (output not shown)".into());
    };
    let mut fields: Vec<(String, Value)> = top.into_iter().map(|(k, v)| (norm(&k), v)).collect();
    // `aws sts assume-role --output json`: {"Credentials": {...}}.
    if let Some(pos) = fields
        .iter()
        .position(|(k, v)| k == "credentials" && v.is_object())
        && let (_, Value::Object(inner)) = fields.remove(pos)
    {
        fields.extend(inner.into_iter().map(|(k, v)| (norm(&k), v)));
    }
    let field = |name: &str| fields.iter().find(|(k, _)| k == name).map(|(_, v)| v);
    if let Some(ver) = field("version")
        && let Some(n) = ver
            .as_i64()
            .or_else(|| ver.as_str().and_then(|s| s.parse().ok()))
        && n != 1
    {
        return Err(format!("login command output has Version {n} (want 1)"));
    }
    let text = |name: &str, label: &str| -> Result<Option<String>, String> {
        match field(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) if s.trim().is_empty() => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.trim().to_string())),
            Some(_) => Err(format!("login command output: {label} is not a string")),
        }
    };
    let need = |name: &str, label: &str| -> Result<String, String> {
        text(name, label)?.ok_or_else(|| format!("login command output has no {label}"))
    };
    let access_key_id = need("accesskeyid", "AccessKeyId")?;
    let secret_access_key = need("secretaccesskey", "SecretAccessKey")?;
    let session_token = text("sessiontoken", "SessionToken")?;
    let expiration = match field("expiration") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.trim().is_empty() => None,
        Some(Value::String(s)) => Some(parse_rfc3339(s.trim()).ok_or_else(|| {
            format!("login command output: Expiration `{s}` is not an RFC 3339 time")
        })?),
        Some(Value::Number(n)) => {
            let n = n
                .as_u64()
                .ok_or("login command output: Expiration is not a time")?;
            // Epoch seconds, or milliseconds when that large.
            let secs = if n > 100_000_000_000 { n / 1000 } else { n };
            Some(UNIX_EPOCH + Duration::from_secs(secs))
        }
        Some(_) => return Err("login command output: Expiration is not a time".into()),
    };
    Ok(Printed {
        access_key_id,
        secret_access_key,
        session_token,
        expiration,
    })
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's
/// `days_from_civil`).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Parse `YYYY-MM-DDTHH:MM:SS[.frac](Z|+HH:MM|-HH:MM)` (`t` / `z` / a
/// space separator accepted; fractions dropped).
pub fn parse_rfc3339(s: &str) -> Option<SystemTime> {
    let b = s.as_bytes();
    let num = |r: std::ops::Range<usize>| -> Option<i64> {
        let part = s.get(r)?;
        part.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    if !matches!(b[10], b'T' | b't' | b' ') {
        return None;
    }
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, sec) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    let mut i = 19;
    if b.get(i) == Some(&b'.') {
        i += 1;
        let start = i;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == start {
            return None;
        }
    }
    let offset = match b.get(i)? {
        b'Z' | b'z' if i + 1 == b.len() => 0,
        sign @ (b'+' | b'-') => {
            let rest = s.get(i + 1..)?;
            let (oh, om) = match rest.len() {
                5 if rest.as_bytes()[2] == b':' => (num(i + 1..i + 3)?, num(i + 4..i + 6)?),
                4 => (num(i + 1..i + 3)?, num(i + 3..i + 5)?),
                _ => return None,
            };
            let o = oh * 3600 + om * 60;
            if *sign == b'+' { o } else { -o }
        }
        _ => return None,
    };
    let days = days_from_civil(y, mo as u32, d as u32);
    let secs = days * 86_400 + h * 3600 + mi * 60 + sec - offset;
    u64::try_from(secs)
        .ok()
        .map(|s| UNIX_EPOCH + Duration::from_secs(s))
}

/// `t` as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn rfc3339(t: SystemTime) -> String {
    let secs = t
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let (y, m, d) = sigv4::civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

impl TokenExchange for CommandExchange {
    fn name(&self) -> &'static str {
        "login command"
    }

    fn inputs(&self) -> &'static [&'static str] {
        INPUTS
    }

    fn origin(&self) -> &'static str {
        LOGIN_CMD
    }

    fn exchange<'a>(
        &'a self,
        env: &'a CloudEnv,
        region: &'a str,
    ) -> BoxFut<'a, Result<Creds, AuthError>> {
        Box::pin(async move {
            let Some(template) = env.get(LOGIN_CMD) else {
                return Err(AuthError::NotConfigured(format!(
                    "set {LOGIN_CMD} in the profile"
                )));
            };
            let line = expand(template, env)?;
            let ttl = ttl(env)?;
            let password = env.get("CLOUD_PASSWORD");

            let mut cmd = tokio::process::Command::new("sh");
            cmd.arg("-c")
                .arg(&line)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            if let Some(d) = &self.cwd {
                cmd.current_dir(d);
            }
            // The profile's env part (what every child a session spawns
            // gets), then the resolved placeholder values, so a script
            // can read $CLOUD_PASSWORD instead of taking it on argv.
            kludge_tab_api::apply_env(cmd.as_std_mut(), env.env_part());
            for (_, key) in PLACEHOLDERS {
                if let Some(v) = value(env, key) {
                    cmd.env(key, v);
                }
            }
            let mut child = cmd
                .spawn()
                .map_err(|e| AuthError::Failed(format!("{LOGIN_CMD}: could not start sh: {e}")))?;
            // Both pipes are read as they fill, into buffers that outlive
            // the timeout: a command that prompts and then waits (an MFA
            // code on /dev/tty) is killed with what it printed so far.
            let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
            let (out_pipe, err_pipe) = (child.stdout.take(), child.stderr.take());
            let run = async {
                let (status, _, _) = tokio::join!(
                    child.wait(),
                    drain(out_pipe, &mut stdout),
                    drain(err_pipe, &mut stderr)
                );
                status
            };
            let status = match tokio::time::timeout(self.timeout, run).await {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => {
                    return Err(AuthError::Failed(format!("{LOGIN_CMD}: {e}")));
                }
                Err(_) => {
                    let _ = child.start_kill();
                    let err = stderr_line(&stderr, password);
                    let after = format!(
                        "{LOGIN_CMD} timed out after {}s",
                        self.timeout.as_secs_f32()
                    );
                    return Err(AuthError::Failed(if err.is_empty() {
                        after
                    } else {
                        format!("{after}: {err}")
                    }));
                }
            };
            if !status.success() {
                let how = match status.code() {
                    Some(c) => format!("exited with code {c}"),
                    None => "was killed by a signal".to_string(),
                };
                let err = stderr_line(&stderr, password);
                return Err(AuthError::Failed(if err.is_empty() {
                    format!("{LOGIN_CMD} {how} (no stderr)")
                } else {
                    format!("{LOGIN_CMD} {how}: {err}")
                }));
            }
            let p = parse_output(&stdout).map_err(AuthError::Failed)?;
            Ok(Creds {
                access_key_id: p.access_key_id,
                secret_access_key: p.secret_access_key,
                session_token: p.session_token,
                region: region.to_string(),
                expires_at: Some(p.expiration.unwrap_or_else(|| (self.clock)() + ttl)),
                kind: CredKind::Token,
                stored: false,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{AccountLogin, CredCache, CredentialSource};
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    const PW: &str = "p'w d$x-SECRET";

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    /// A fresh temp dir for one test.
    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kludge-cloud-cmd-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// `body` as an executable `sh` script in `d`.
    fn script(d: &Path, name: &str, body: &str) -> PathBuf {
        let p = d.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    fn profile(cmd: &str, extra: &[(&str, &str)]) -> CloudEnv {
        let mut env = vec![
            ("CLOUD_LOGIN_CMD".to_string(), cmd.to_string()),
            ("CLOUD_USER".into(), "me@example.com".into()),
            ("CLOUD_PASSWORD".into(), PW.into()),
            ("AWS_REGION".into(), "eu-west-1".into()),
            ("CLOUD_ROLE".into(), "ReadOnly".into()),
            ("CLOUD_ACCOUNT".into(), "123456789012".into()),
        ];
        env.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        CloudEnv::new("dev", env, vec![])
    }

    fn fixed_clock(at: Arc<AtomicU64>) -> Clock {
        Arc::new(move || UNIX_EPOCH + Duration::from_secs(at.load(Ordering::SeqCst)))
    }

    /// The contract end to end: placeholders filled and quoted (the
    /// password with a quote, a space and a `$`), the env part exported,
    /// the JSON parsed, `Expiration` honoured.
    #[test]
    fn a_login_command_yields_credentials_with_its_expiry() {
        let d = dir("ok");
        let args = d.join("args");
        let envf = d.join("env");
        let s = script(
            &d,
            "login.sh",
            &format!(
                "printf '%s\\n' \"$@\" > '{}'\n\
                 printf '%s|%s\\n' \"$MY_VAR\" \"$CLOUD_PASSWORD\" > '{}'\n\
                 echo '{{\"Version\":1,\"AccessKeyId\":\"ASIAOK\",\"SecretAccessKey\":\"sek\",\
                 \"SessionToken\":\"tok\",\"Expiration\":\"2030-01-02T03:04:05Z\"}}'",
                args.display(),
                envf.display()
            ),
        );
        let env = profile(
            &format!(
                "{} {{user}} {{password}} {{region}} {{role}} {{account}} {{other}}",
                s.display()
            ),
            &[("MY_VAR", "from-env-part")],
        );
        let src = AccountLogin::new();
        let c = rt().block_on(src.credentials(&env)).unwrap();
        assert_eq!(c.access_key_id, "ASIAOK");
        assert_eq!(c.secret_access_key, "sek");
        assert_eq!(c.session_token.as_deref(), Some("tok"));
        assert_eq!(c.region, "eu-west-1");
        assert_eq!(c.kind, CredKind::Token);
        assert_eq!(c.expires_at, parse_rfc3339("2030-01-02T03:04:05Z"));
        assert_eq!(rfc3339(c.expires_at.unwrap()), "2030-01-02T03:04:05Z");
        assert_eq!(
            std::fs::read_to_string(&args).unwrap(),
            format!("me@example.com\n{PW}\neu-west-1\nReadOnly\n123456789012\n{{other}}\n")
        );
        assert_eq!(
            std::fs::read_to_string(&envf).unwrap(),
            format!("from-env-part|{PW}\n")
        );
        assert!(!format!("{c:?}").contains("sek"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// No `Expiration`: `CLOUD_TOKEN_TTL_MIN` from now; the cache keeps
    /// the set while it is outside the refresh margin and re-runs the
    /// command once it is inside.
    #[test]
    fn refresh_reruns_the_command() {
        let d = dir("refresh");
        let n = d.join("n");
        let s = script(
            &d,
            "login.sh",
            &format!(
                "c=$(cat '{0}' 2>/dev/null || echo 0); c=$((c+1)); echo $c > '{0}'\n\
                 echo \"{{\\\"aws_access_key_id\\\":\\\"ASIA$c\\\",\\\"aws_secret_access_key\\\":\\\"s\\\"}}\"",
                n.display()
            ),
        );
        let now = Arc::new(AtomicU64::new(2_000_000_000));
        let clock = fixed_clock(now.clone());
        let src = AccountLogin::with_exchange(Arc::new(CommandExchange::with(
            LOGIN_TIMEOUT,
            clock.clone(),
        )));
        let cache = CredCache::with_clock(clock);
        let env = profile(&s.display().to_string(), &[("CLOUD_TOKEN_TTL_MIN", "10")]);
        let rt = rt();
        let a = rt.block_on(cache.get(&env, &src)).unwrap();
        assert_eq!(a.access_key_id, "ASIA1");
        assert_eq!(
            a.expires_at,
            Some(UNIX_EPOCH + Duration::from_secs(2_000_000_000 + 600))
        );
        now.fetch_add(4 * 60, Ordering::SeqCst); // 6 min left: cached
        assert_eq!(
            rt.block_on(cache.get(&env, &src)).unwrap().access_key_id,
            "ASIA1"
        );
        now.fetch_add(2 * 60, Ordering::SeqCst); // 4 min left: refresh
        assert_eq!(
            rt.block_on(cache.get(&env, &src)).unwrap().access_key_id,
            "ASIA2"
        );
        assert_eq!(std::fs::read_to_string(&n).unwrap().trim(), "2");
        // An edit to the exported env part logs in again.
        let mut edited = env.clone();
        edited.env.push(("MY_VAR".into(), "x".into()));
        assert_eq!(
            rt.block_on(cache.get(&edited, &src)).unwrap().access_key_id,
            "ASIA3"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A failing command: its stderr is the error, the password masked;
    /// stdout (which may hold secrets) is never quoted.
    #[test]
    fn failures_surface_stderr_and_never_the_password() {
        let d = dir("fail");
        let s = script(
            &d,
            "login.sh",
            "echo \"stdout $CLOUD_PASSWORD\"\necho \"denied for $CLOUD_USER\" >&2\necho \"pw was $CLOUD_PASSWORD\" >&2\nexit 3",
        );
        let rt = rt();
        let src = AccountLogin::new();
        let e = rt
            .block_on(src.credentials(&profile(&s.display().to_string(), &[])))
            .unwrap_err();
        let msg = e.to_string();
        assert!(
            msg.contains(
                "CLOUD_LOGIN_CMD exited with code 3: denied for me@example.com | pw was ***"
            ),
            "{msg}"
        );
        assert!(!msg.contains("SECRET") && !msg.contains("stdout"), "{msg}");
        assert!(!format!("{e:?}").contains("SECRET"));

        // Exit 0 but not JSON (the password on stdout): not quoted.
        let s = script(&d, "junk.sh", "echo \"oops $CLOUD_PASSWORD\"");
        let e = rt
            .block_on(src.credentials(&profile(&s.display().to_string(), &[])))
            .unwrap_err();
        assert_eq!(
            e,
            AuthError::Failed(
                "login command printed no JSON object on stdout (output not shown)".into()
            )
        );

        // A command that doesn't exist: sh's stderr, still masked.
        let e = rt
            .block_on(src.credentials(&profile("/nonexistent/kludge-login {password}", &[])))
            .unwrap_err();
        let msg = e.to_string();
        assert!(msg.contains("exited with code 127"), "{msg}");
        assert!(!msg.contains("SECRET"), "{msg}");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A placeholder whose key is unset: `NotConfigured` naming it, and
    /// nothing runs.
    #[test]
    fn missing_placeholder_values_are_named() {
        let d = dir("missing");
        let ran = d.join("ran");
        let env = CloudEnv::new(
            "dev",
            vec![
                (
                    "CLOUD_LOGIN_CMD".into(),
                    format!(
                        "touch '{}' {{user}} {{role}} {{account}} {{role}}",
                        ran.display()
                    ),
                ),
                ("CLOUD_USER".into(), "me".into()),
                ("CLOUD_PASSWORD".into(), PW.into()),
                ("AWS_REGION".into(), "eu-west-1".into()),
            ],
            vec![],
        );
        let e = rt()
            .block_on(AccountLogin::new().credentials(&env))
            .unwrap_err();
        assert_eq!(
            e,
            AuthError::NotConfigured(
                "set CLOUD_ROLE, CLOUD_ACCOUNT in the profile (CLOUD_LOGIN_CMD uses it)".into()
            )
        );
        assert!(!ran.exists(), "nothing ran");
        let bad_ttl = profile("true", &[("CLOUD_TOKEN_TTL_MIN", "soon")]);
        assert!(matches!(
            rt().block_on(AccountLogin::new().credentials(&bad_ttl)),
            Err(AuthError::NotConfigured(m)) if m.contains("CLOUD_TOKEN_TTL_MIN")
        ));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The command runs in the session's directory, not the process's.
    #[test]
    fn it_runs_in_the_session_cwd() {
        let d = dir("cwd");
        script(
            &d,
            "login.sh",
            "echo '{\"AccessKeyId\":\"ASIACWD\",\"SecretAccessKey\":\"s\"}'",
        );
        let env = profile("./login.sh", &[]);
        let src = crate::auth::source_in(&env, &d).unwrap();
        let c = rt().block_on(src.credentials(&env)).unwrap();
        assert_eq!(c.access_key_id, "ASIACWD");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_slow_command_times_out() {
        let src = AccountLogin::with_exchange(Arc::new(CommandExchange::with(
            Duration::from_millis(200),
            Arc::new(SystemTime::now),
        )));
        // The message names the configured timeout, so it proves which one
        // fired; the bound is a hang-catcher against waiting for the
        // killed child (a minute-long sleep), not a speed claim.
        let started = std::time::Instant::now();
        let e = rt()
            .block_on(src.credentials(&profile("exec sleep 60", &[])))
            .unwrap_err();
        assert_eq!(
            e,
            AuthError::Failed("CLOUD_LOGIN_CMD timed out after 0.2s".into())
        );
        assert!(started.elapsed() < Duration::from_secs(30));
    }

    /// A command that prompts (an MFA code it would read from /dev/tty)
    /// and then waits is killed at the timeout with what it printed: one
    /// line, the password masked. (The prompt is written at once; the 2 s
    /// timeout is only how long the test waits for the kill.)
    #[test]
    fn a_timed_out_prompt_keeps_its_stderr() {
        let src = AccountLogin::with_exchange(Arc::new(CommandExchange::with(
            Duration::from_secs(2),
            Arc::new(SystemTime::now),
        )));
        let cmd = "echo \"signing in with $CLOUD_PASSWORD\" >&2; \
                   printf 'Enter MFA code: ' >&2; exec sleep 60";
        let e = rt()
            .block_on(src.credentials(&profile(cmd, &[])))
            .unwrap_err();
        let AuthError::Failed(msg) = e else {
            panic!("{e:?}")
        };
        assert!(
            msg.starts_with("CLOUD_LOGIN_CMD timed out after 2s: signing in with ")
                && msg.ends_with(" | Enter MFA code:"),
            "{msg}"
        );
        assert!(!msg.contains(PW) && !msg.contains('\n'), "{msg}");
    }

    #[test]
    fn expand_quotes_and_does_not_re_expand() {
        let env = CloudEnv::new(
            "dev",
            vec![
                ("CLOUD_USER".into(), "{role}".into()),
                ("CLOUD_ROLE".into(), "it's".into()),
                ("AWS_DEFAULT_REGION".into(), "us-east-2".into()),
            ],
            vec![],
        );
        assert_eq!(
            expand("x {user} {role} {region} {nope} {", &env).unwrap(),
            r"x '{role}' 'it'\''s' 'us-east-2' {nope} {"
        );
        assert_eq!(expand("plain", &CloudEnv::default()).unwrap(), "plain");
    }

    /// The password never reaches `sh -c`'s argv: `{password}` is the
    /// variable the login's environment carries, which `sh` expands.
    #[test]
    fn the_password_is_never_in_the_command_line() {
        let env = CloudEnv::new(
            "dev",
            vec![
                ("CLOUD_USER".into(), "me".into()),
                ("CLOUD_PASSWORD".into(), "pw-fake-it's".into()),
            ],
            vec![],
        );
        let line = expand("login {user} {password}", &env).unwrap();
        assert_eq!(line, "login 'me' \"$CLOUD_PASSWORD\"");
        assert!(!line.contains("pw-fake"), "{line}");
        // A template that quoted the placeholder itself keeps working.
        for t in ["login --pw '{password}'", "login --pw \"{password}\""] {
            assert_eq!(
                expand(t, &env).unwrap(),
                "login --pw \"$CLOUD_PASSWORD\"",
                "{t}"
            );
        }
    }

    #[test]
    fn output_shapes() {
        let p = parse_output(
            br#"{"accessKeyId":"A","secretAccessKey":"S","sessionToken":"T","expiration":"2030-01-01T00:00:00.123+02:00"}"#,
        )
        .unwrap();
        assert_eq!(
            (p.access_key_id.as_str(), p.secret_access_key.as_str()),
            ("A", "S")
        );
        assert_eq!(p.session_token.as_deref(), Some("T"));
        assert_eq!(p.expiration, parse_rfc3339("2029-12-31T22:00:00Z"));
        // `aws sts assume-role` output.
        let p = parse_output(
            br#"{"Credentials":{"AccessKeyId":"A2","SecretAccessKey":"S2","SessionToken":"T2","Expiration":"2030-01-01T00:00:00+00:00"},"AssumedRoleUser":{}}"#,
        )
        .unwrap();
        assert_eq!(p.access_key_id, "A2");
        assert_eq!(p.expiration, parse_rfc3339("2030-01-01T00:00:00Z"));
        // Upper snake, epoch seconds, no token.
        let p = parse_output(
            br#"{"AWS_ACCESS_KEY_ID":"A3","AWS_SECRET_ACCESS_KEY":"S3","Expiration":1900000000}"#,
        )
        .unwrap();
        assert_eq!(p.session_token, None);
        assert_eq!(
            p.expiration,
            Some(UNIX_EPOCH + Duration::from_secs(1_900_000_000))
        );
        let err = |b: &[u8]| parse_output(b).err().unwrap();
        assert_eq!(
            err(br#"{"AccessKeyId":"A"}"#),
            "login command output has no SecretAccessKey"
        );
        assert_eq!(
            err(br#"{"Version":2,"AccessKeyId":"A","SecretAccessKey":"S"}"#),
            "login command output has Version 2 (want 1)"
        );
        assert!(
            err(br#"{"AccessKeyId":"A","SecretAccessKey":"S","Expiration":"tomorrow"}"#)
                .contains("not an RFC 3339 time")
        );
        assert!(!err(b"SECRET=xyz").contains("xyz"));
    }

    #[test]
    fn rfc3339_round_trip() {
        for s in [
            "1970-01-01T00:00:00Z",
            "2000-02-29T12:34:56Z",
            "2026-09-30T23:59:59Z",
        ] {
            assert_eq!(rfc3339(parse_rfc3339(s).unwrap()), s);
        }
        assert_eq!(
            parse_rfc3339("2026-09-30 10:00:00-0130"),
            parse_rfc3339("2026-09-30T11:30:00Z")
        );
        for bad in [
            "2026-13-01T00:00:00Z",
            "2026-09-30T00:00:00",
            "2026-09-30",
            "x",
        ] {
            assert!(parse_rfc3339(bad).is_none(), "{bad}");
        }
    }
}
