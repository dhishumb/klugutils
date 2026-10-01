//! `kludge cloud check`: resolve a profile's credentials, then one
//! read-only probe per configured service - S3 `ListBuckets`, DynamoDB
//! `ListTables`, Valkey `PING` + `INFO server` - through the same
//! [`Backends`] the tab uses (real clients from the CLI, mocks in tests).
//! Nothing secret is printed: the credentials line names the source
//! kind and the expiry, never a value.

use std::time::{Duration, Instant, SystemTime};

use crate::Backends;
use crate::auth::command::rfc3339;
use crate::auth::{AuthError, CloudEnv, CredCache, CredKind, Creds, SOURCE_KEYS, source_for};
use crate::aws::Access;
use crate::valkey;
use crate::window::sanitize;

/// `ListTables` pages one check reads at most (100 names a page).
const TABLE_PAGES: usize = 50;

/// One line's verdict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Ok(String),
    Fail(String),
    /// Not configured in the profile: neither a pass nor a failure.
    Skip(String),
}

/// One checked thing: `credentials`, `s3`, `dynamodb`, `valkey`.
#[derive(Clone, Debug)]
pub struct Line {
    pub what: &'static str,
    pub status: Status,
    /// How long it took (`None` when nothing ran).
    pub took: Option<Duration>,
}

/// Everything one check found.
#[derive(Clone, Debug)]
pub struct Report {
    pub profile: String,
    pub lines: Vec<Line>,
}

impl Report {
    /// Did anything fail?
    pub fn failed(&self) -> bool {
        self.lines
            .iter()
            .any(|l| matches!(l.status, Status::Fail(_)))
    }

    /// Did anything run and pass?
    pub fn any_ok(&self) -> bool {
        self.lines.iter().any(|l| matches!(l.status, Status::Ok(_)))
    }

    /// The process exit code: 1 when a configured service failed, or
    /// when nothing was configured to check; else 0.
    pub fn exit_code(&self) -> i32 {
        i32::from(self.failed() || !self.any_ok())
    }

    /// The printed report (ASCII; one line per check, then a verdict).
    pub fn render(&self) -> String {
        let mut out = format!("kludge cloud check - profile `{}`\n", self.profile);
        for l in &self.lines {
            let body = match &l.status {
                Status::Ok(d) => format!("ok    {d}"),
                Status::Fail(e) => format!("fail: {e}"),
                Status::Skip(w) => format!("skip: {w}"),
            };
            let took = l
                .took
                .map(|d| format!("  ({} ms)", d.as_millis()))
                .unwrap_or_default();
            let line = format!("{:<12} {body}{took}", l.what);
            out.push_str(&sanitize(&line, 0, usize::MAX));
            out.push('\n');
        }
        out.push_str(if self.failed() {
            "result: FAILED\n"
        } else if !self.any_ok() {
            "result: nothing configured to check\n"
        } else {
            "result: ok\n"
        });
        out
    }
}

fn plural(n: usize, one: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {one}s")
    }
}

/// The credentials line's detail: kind and expiry, no value.
fn cred_detail(source: &str, c: &Creds, now: SystemTime) -> String {
    match (c.kind, c.expires_at) {
        (CredKind::Static, _) | (_, None) => format!("{source} (no expiry)"),
        (CredKind::Token, Some(at)) => {
            let left = c.info().left(now).unwrap_or_default();
            if c.stored {
                format!("{source}, stored, {left} (expires {})", rfc3339(at))
            } else {
                format!("{source}, expires {} ({left})", rfc3339(at))
            }
        }
    }
}

/// `valkey 8.0.0` / `redis 7.2.4` from an `INFO server` reply.
fn server_version(info: &str) -> Option<String> {
    for (field, name) in [("valkey_version:", "valkey"), ("redis_version:", "redis")] {
        if let Some(v) = info
            .lines()
            .find_map(|l| l.trim().strip_prefix(field))
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            return Some(format!("{name} {v}"));
        }
    }
    None
}

/// Check `env` against `b`, credentials through `cache`, `now` for the
/// expiry labels.
pub async fn run(env: &CloudEnv, b: &Backends, cache: &CredCache, now: SystemTime) -> Report {
    let mut lines = Vec::new();

    // Credentials.
    let source = source_for(env);
    let creds: Option<Result<Creds, AuthError>> = match &source {
        None => {
            lines.push(Line {
                what: "credentials",
                status: Status::Skip(format!(
                    "not configured (set {SOURCE_KEYS}, and AWS_REGION)"
                )),
                took: None,
            });
            None
        }
        Some(src) => {
            let t = Instant::now();
            let r = cache.get(env, &**src).await;
            let status = match &r {
                Ok(c) => Status::Ok(cred_detail(src.name(), c, now)),
                Err(e) => Status::Fail(format!("{} - {e}", src.name())),
            };
            lines.push(Line {
                what: "credentials",
                status,
                took: Some(t.elapsed()),
            });
            Some(r)
        }
    };
    let creds_ok = creds.as_ref().and_then(|r| r.as_ref().ok()).cloned();
    let access = Access {
        env: env.clone(),
        creds: creds_ok.clone(),
    };
    // What an AWS service gets when there are no usable credentials.
    let no_creds = || match &creds {
        None => Status::Skip("no AWS credentials in the profile".into()),
        Some(_) => Status::Fail("no credentials (see above)".into()),
    };

    // S3.
    if creds_ok.is_some() {
        let t = Instant::now();
        let status = match b.s3.list_buckets(&access).await {
            Ok(v) => Status::Ok(format!("ListBuckets: {}", plural(v.len(), "bucket"))),
            Err(e) => Status::Fail(e),
        };
        lines.push(Line {
            what: "s3",
            status,
            took: Some(t.elapsed()),
        });
    } else {
        lines.push(Line {
            what: "s3",
            status: no_creds(),
            took: None,
        });
    }

    // DynamoDB: every page of names (bounded).
    if creds_ok.is_some() {
        let t = Instant::now();
        let mut n = 0usize;
        let mut start: Option<String> = None;
        let mut status = None;
        for _ in 0..TABLE_PAGES {
            match b.ddb.list_tables(&access, start.as_deref()).await {
                Ok(p) => {
                    n += p.names.len();
                    start = p.next;
                    if start.is_none() {
                        break;
                    }
                }
                Err(e) => {
                    status = Some(Status::Fail(e));
                    break;
                }
            }
        }
        let status = status.unwrap_or_else(|| {
            let more = if start.is_some() { "+" } else { "" };
            Status::Ok(format!("ListTables: {}{more}", plural(n, "table")))
        });
        lines.push(Line {
            what: "dynamodb",
            status,
            took: Some(t.elapsed()),
        });
    } else {
        lines.push(Line {
            what: "dynamodb",
            status: no_creds(),
            took: None,
        });
    }

    // Valkey: only when the profile names one.
    let named = env.get("VALKEY_URL").is_some() || env.get("VALKEY_HOST").is_some();
    let line = match valkey::target_from_env(env) {
        Err(e) if !named => Line {
            what: "valkey",
            status: Status::Skip(format!("not configured ({e})")),
            took: None,
        },
        Err(e) => Line {
            what: "valkey",
            status: Status::Fail(e),
            took: None,
        },
        Ok(t) if t.iam.is_some() && creds_ok.is_none() => Line {
            what: "valkey",
            status: match no_creds() {
                Status::Skip(_) => {
                    Status::Fail("IAM auth needs AWS credentials, and the profile has none".into())
                }
                s => s,
            },
            took: None,
        },
        Ok(_) => {
            let t = Instant::now();
            let status = match b.kv.ping(&access).await {
                Err(e) => Status::Fail(e),
                Ok(pong) => match b.kv.info(&access).await {
                    Ok(info) => Status::Ok(match server_version(&info) {
                        Some(v) => format!("PING: {pong}, {v}"),
                        None => format!("PING: {pong}, INFO: no version"),
                    }),
                    Err(e) => Status::Fail(format!("PING ok, INFO server: {e}")),
                },
            };
            Line {
                what: "valkey",
                status,
                took: Some(t.elapsed()),
            }
        }
    };
    lines.push(line);

    Report {
        profile: env.profile.clone(),
        lines,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{Down, Mocks, configured_env};
    use std::sync::Arc;

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    /// Strip the `(N ms)` timings so a report compares exactly.
    fn untimed(s: &str) -> String {
        s.lines()
            .map(|l| match l.rfind("  (") {
                Some(i) if l.ends_with(" ms)") => &l[..i],
                _ => l,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn everything_ok_with_mocks() {
        let m = Mocks::sample();
        let env = configured_env("dev");
        let r = rt().block_on(run(
            &env,
            &m.backends(),
            &CredCache::new(),
            SystemTime::now(),
        ));
        assert_eq!(r.exit_code(), 0);
        let text = r.render();
        assert_eq!(
            untimed(&text),
            "kludge cloud check - profile `dev`\n\
             credentials  ok    static (no expiry)\n\
             s3           ok    ListBuckets: 2 buckets\n\
             dynamodb     ok    ListTables: 2 tables\n\
             valkey       ok    PING: PONG, valkey 8.0.0\n\
             result: ok"
        );
        assert!(text.contains(" ms)\n"), "timed: {text}");
        assert!(
            !text.contains("mock-secret") && !text.contains("AKIAMOCK"),
            "{text}"
        );
        assert!(m.kv.calls.lock().unwrap().iter().any(|c| c == "PING"));
    }

    #[test]
    fn a_failing_service_fails_the_check() {
        let m = Mocks::sample();
        let down = Arc::new(Down::new("s3: AccessDenied: no"));
        let mut b = m.backends();
        b.s3 = down.clone();
        let r = rt().block_on(run(
            &configured_env("dev"),
            &b,
            &CredCache::new(),
            SystemTime::now(),
        ));
        assert_eq!(r.exit_code(), 1);
        let t = untimed(&r.render());
        assert!(
            t.contains("s3           fail: s3: AccessDenied: no\n"),
            "{t}"
        );
        assert!(t.contains("dynamodb     ok"), "the others still run: {t}");
        assert!(t.ends_with("result: FAILED"), "{t}");
        assert_eq!(*down.calls.lock().unwrap(), vec!["ListBuckets".to_string()]);
    }

    /// No source: AWS services skipped, Valkey alone decides; nothing
    /// configured at all is exit 1.
    #[test]
    fn unconfigured_services_are_skipped() {
        let m = Mocks::sample();
        let only_valkey = CloudEnv::new(
            "kv",
            vec![("VALKEY_URL".into(), "redis://h:6379".into())],
            vec![],
        );
        let r = rt().block_on(run(
            &only_valkey,
            &m.backends(),
            &CredCache::new(),
            SystemTime::now(),
        ));
        let t = untimed(&r.render());
        assert!(t.contains("credentials  skip: not configured (set AWS_ACCESS_KEY_ID + AWS_SECRET_ACCESS_KEY (static keys) or CLOUD_LOGIN_CMD"), "{t}");
        assert!(
            t.contains("s3           skip: no AWS credentials in the profile"),
            "{t}"
        );
        assert!(t.contains("valkey       ok"), "{t}");
        assert_eq!(r.exit_code(), 0);
        assert!(
            m.s3.calls.lock().unwrap().is_empty(),
            "nothing probed without creds"
        );

        let r = rt().block_on(run(
            &CloudEnv::new("empty", vec![], vec![]),
            &m.backends(),
            &CredCache::new(),
            SystemTime::now(),
        ));
        let t = untimed(&r.render());
        assert!(
            t.contains("valkey       skip: not configured (set VALKEY_URL"),
            "{t}"
        );
        assert!(t.ends_with("result: nothing configured to check"), "{t}");
        assert_eq!(r.exit_code(), 1);
    }

    /// A credentials failure fails the AWS services without probing
    /// them, and the error names what to set - never a value.
    #[test]
    fn a_credentials_failure_fails_the_aws_services() {
        let m = Mocks::sample();
        let env = CloudEnv::new(
            "work",
            vec![
                (
                    "CLOUD_LOGIN_CMD".into(),
                    "login {user} {password} {role}".into(),
                ),
                ("CLOUD_USER".into(), "me".into()),
                ("CLOUD_PASSWORD".into(), "hunter2-SECRET".into()),
                ("AWS_REGION".into(), "eu-west-1".into()),
            ],
            vec![],
        );
        let r = rt().block_on(run(
            &env,
            &m.backends(),
            &CredCache::new(),
            SystemTime::now(),
        ));
        let t = untimed(&r.render());
        assert!(
            t.contains("credentials  fail: login command - not configured: set CLOUD_ROLE in the profile (CLOUD_LOGIN_CMD uses it)"),
            "{t}"
        );
        assert!(
            t.contains("s3           fail: no credentials (see above)"),
            "{t}"
        );
        assert!(t.contains("valkey       skip"), "{t}");
        assert!(!t.contains("SECRET"), "{t}");
        assert_eq!(r.exit_code(), 1);
        assert!(m.s3.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn token_expiry_is_shown_and_versions_parsed() {
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_900_000_000);
        let c = Creds {
            access_key_id: "A".into(),
            secret_access_key: "S".into(),
            session_token: None,
            region: "r".into(),
            expires_at: Some(at),
            kind: CredKind::Token,
            stored: false,
        };
        assert_eq!(
            cred_detail("login command", &c, at - Duration::from_secs(54 * 60 + 5)),
            "login command, expires 2030-03-17T17:46:40Z (54m left)"
        );
        let stored = Creds { stored: true, ..c };
        assert_eq!(
            cred_detail(
                "login command",
                &stored,
                at - Duration::from_secs(54 * 60 + 5)
            ),
            "login command, stored, 54m left (expires 2030-03-17T17:46:40Z)"
        );
        assert_eq!(
            server_version("# Server\r\nredis_version:7.2.4\r\n").as_deref(),
            Some("redis 7.2.4")
        );
        assert_eq!(server_version("nothing"), None);
    }
}
