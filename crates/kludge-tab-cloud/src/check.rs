//! `kludge cloud check`: resolve a profile's credentials, then one
//! read-only probe per configured service - S3 `ListBuckets`, DynamoDB
//! `ListTables`, Valkey `PING` + `INFO server` - through the same
//! [`Backends`] the tab uses (real clients from the CLI, mocks in tests).
//! Valkey is the profile's own connection or a stored one
//! ([`ValkeyPick`]); `--all-valkey` probes every one, a line each.
//! A resource-scoped profile (`S3_BUCKETS` / `DYNAMODB_TABLES`) is
//! probed on its first configured bucket (`ListObjectsV2`, one key) /
//! table (`DescribeTable`) instead of the account-wide listing, and the
//! line says so.
//! An `elasticache` line: the three `Describe*` calls the Valkey view's
//! `[aws]` section lists with (`DescribeServerlessCaches`,
//! `DescribeReplicationGroups`, `DescribeUsers`), counts only; all refused
//! is a skip that says so (the role may be resource-scoped), any other
//! error a failure. The profile's `ELASTICACHE_CACHES` entries are Valkey
//! connections too (`aws:<name>`, IAM auth as `VALKEY_USER` or the
//! cache's first IAM user).
//! With `VAULT_ADDRESS` set, a `vault` line: the AWS IAM login and a
//! `LIST` of the KV top level (never a secret read) - the address, the
//! role, the lease, or Vault's error.
//! A `lambda` line: `ListFunctions` (every page, the count), or with
//! `LAMBDA_FUNCTIONS` each named function's `GetFunction`; a refused
//! `ListFunctions` is a skip that names `LAMBDA_FUNCTIONS` (the role may
//! be scoped), any other error a failure.
//! Nothing secret is printed: the credentials line names the source
//! kind and the expiry, never a value; the vault line never the token.

use std::time::{Duration, Instant, SystemTime};

use crate::Backends;
use crate::auth::command::rfc3339;
use crate::auth::{
    AuthError, CloudEnv, CredCache, CredKind, Creds, not_configured_reason, source_for,
};
use crate::aws::Access;
use crate::connections::{self, PROFILE_CONN, ValkeyConn};
use crate::elasticache::{self, AwsRow, Discovery};
use crate::lambda;
use crate::scoped;
use crate::valkey;
use crate::vault::{self, VaultConfig};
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

/// Which Valkey connection(s) a check probes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ValkeyPick {
    /// The profile's own (`VALKEY_URL` / `VALKEY_HOST`), else the first
    /// stored connection.
    #[default]
    Default,
    /// The connection called this (`profile` = the profile's own).
    Named(String),
    /// Every connection, one `valkey:<name>` line each.
    All,
}

/// One checked thing: `credentials`, `s3`, `dynamodb`, `valkey`
/// (`valkey:<name>` with `--all-valkey`).
#[derive(Clone, Debug)]
pub struct Line {
    pub what: String,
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

/// One Valkey probe (`PING` + `INFO server`) against `venv`'s target.
async fn probe_valkey(
    what: String,
    venv: &CloudEnv,
    named: bool,
    b: &Backends,
    creds_ok: &Option<Creds>,
    no_creds: Status,
) -> Line {
    match valkey::target_from_env(venv) {
        Err(e) if !named => Line {
            what,
            status: Status::Skip(format!("not configured ({e})")),
            took: None,
        },
        Err(e) => Line {
            what,
            status: Status::Fail(e),
            took: None,
        },
        Ok(t) if t.iam.is_some() && creds_ok.is_none() => Line {
            what,
            status: match no_creds {
                Status::Skip(_) => {
                    Status::Fail("IAM auth needs AWS credentials, and the profile has none".into())
                }
                s => s,
            },
            took: None,
        },
        Ok(_) => {
            let access = Access {
                env: venv.clone(),
                creds: creds_ok.clone(),
            };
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
                what,
                status,
                took: Some(t.elapsed()),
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
/// expiry labels; Valkey is the profile's own connection.
pub async fn run(env: &CloudEnv, b: &Backends, cache: &CredCache, now: SystemTime) -> Report {
    run_with(env, b, cache, now, &[], &ValkeyPick::Default).await
}

/// [`run`] with the stored Valkey connections `conns` and which of them
/// (and the profile's own) to probe.
pub async fn run_with(
    env: &CloudEnv,
    b: &Backends,
    cache: &CredCache,
    now: SystemTime,
    conns: &[ValkeyConn],
    pick: &ValkeyPick,
) -> Report {
    let mut lines = Vec::new();

    // Credentials.
    let source = source_for(env);
    let creds: Option<Result<Creds, AuthError>> = match &source {
        None => {
            lines.push(Line {
                what: "credentials".into(),
                status: Status::Skip(not_configured_reason(env)),
                took: None,
            });
            None
        }
        Some(src) => {
            let t = Instant::now();
            let r = cache.get(env, &**src).await;
            let status = match &r {
                Ok(c) => Status::Ok(cred_detail(&src.label(), c, now)),
                Err(e) => Status::Fail(format!("{} - {e}", src.label())),
            };
            lines.push(Line {
                what: "credentials".into(),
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

    // S3: the first configured bucket, else the account's list.
    if creds_ok.is_some() {
        let t = Instant::now();
        let status = match scoped::configured_buckets(env) {
            Some(names) => {
                let what = format!(
                    "ListObjectsV2 s3://{} (S3_BUCKETS, first of {})",
                    names[0],
                    names.len()
                );
                match b.s3.probe(&access, &names[0]).await {
                    Ok(n) => Status::Ok(format!("{what}: {}", plural(n, "key"))),
                    Err(e) => Status::Fail(format!(
                        "{what}: {}",
                        scoped::hint(e, "s3:ListBucket", &names[0])
                    )),
                }
            }
            None => match b.s3.list_buckets(&access).await {
                Ok(v) => Status::Ok(format!("ListBuckets: {}", plural(v.len(), "bucket"))),
                Err(e) => Status::Fail(e),
            },
        };
        lines.push(Line {
            what: "s3".into(),
            status,
            took: Some(t.elapsed()),
        });
    } else {
        lines.push(Line {
            what: "s3".into(),
            status: no_creds(),
            took: None,
        });
    }

    // DynamoDB: the first configured table, else every page of names
    // (bounded).
    if let (Some(names), true) = (scoped::configured_tables(env), creds_ok.is_some()) {
        let t = Instant::now();
        let what = format!(
            "DescribeTable {} (DYNAMODB_TABLES, first of {})",
            names[0],
            names.len()
        );
        let status = match b.ddb.describe(&access, &names[0]).await {
            Ok(d) => Status::Ok(format!(
                "{what}: {}, {} items",
                if d.status.is_empty() { "?" } else { &d.status },
                d.item_count.map_or("?".into(), |n| n.to_string())
            )),
            Err(e) => Status::Fail(format!(
                "{what}: {}",
                scoped::hint(e, "dynamodb:DescribeTable", &names[0])
            )),
        };
        lines.push(Line {
            what: "dynamodb".into(),
            status,
            took: Some(t.elapsed()),
        });
    } else if creds_ok.is_some() {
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
            what: "dynamodb".into(),
            status,
            took: Some(t.elapsed()),
        });
    } else {
        lines.push(Line {
            what: "dynamodb".into(),
            status: no_creds(),
            took: None,
        });
    }

    // ElastiCache: the describes the `[aws]` section lists with.
    let discovery = if creds_ok.is_some() {
        let t = Instant::now();
        let r = elasticache::discover(&*b.ec, &access).await;
        let status = elasticache_status(env, &r);
        lines.push(Line {
            what: "elasticache".into(),
            status,
            took: Some(t.elapsed()),
        });
        r.ok()
    } else {
        lines.push(Line {
            what: "elasticache".into(),
            status: no_creds(),
            took: None,
        });
        None
    };

    // Valkey: the picked connection(s); with none named, the profile's
    // own (skipped when it names none), else the first stored one, else
    // the first `ELASTICACHE_CACHES` entry.
    let entries = connections::entries(env, conns);
    let (own, shared) = elasticache::profile_caches(env);
    let aws = elasticache::merge(&[], &own, &shared);
    let names = || {
        entries
            .iter()
            .map(|e| e.name.clone())
            .chain(aws.iter().map(|r| r.id.clone()))
    };
    let targets: Vec<String> = match pick {
        ValkeyPick::All => names().collect(),
        ValkeyPick::Named(n) => {
            let n = n.trim().to_ascii_lowercase();
            let id = format!("{}{n}", elasticache::AWS_ID);
            if !conns.iter().any(|c| c.name == n) && aws.iter().any(|r| r.id == id) {
                vec![id]
            } else {
                vec![n]
            }
        }
        ValkeyPick::Default => names().next().into_iter().collect(),
    };
    let all = *pick == ValkeyPick::All;
    // No connection at all: say how to add one (the profile's VALKEY_*
    // keys are legacy).
    if targets.is_empty() {
        lines.push(Line {
            what: "valkey".into(),
            status: Status::Skip(
                "not configured (no connection: n in the Cloud tab's Valkey view, or kludge cloud valkey add <name> --aws|--manual --host <h>)"
                    .into(),
            ),
            took: None,
        });
    }
    for name in targets {
        let what = if all {
            format!("valkey:{name}")
        } else {
            "valkey".into()
        };
        let resolved = match aws.iter().find(|r| r.id == name) {
            Some(row) => Some(aws_env(env, row, discovery.as_ref())),
            None => connections::resolve(env, conns, &name),
        };
        let line = match resolved {
            None => Line {
                what,
                status: Status::Fail(format!(
                    "no Valkey connection `{name}` (kludge cloud valkey list)"
                )),
                took: None,
            },
            Some(Err(e)) => Line {
                what,
                status: Status::Fail(e),
                took: None,
            },
            Some(Ok(venv)) => {
                let named = name != PROFILE_CONN || connections::profile_names_one(env);
                probe_valkey(what, &venv, named, b, &creds_ok, no_creds()).await
            }
        };
        lines.push(line);
    }

    // Lambda: the named functions, else the account's list.
    lines.push(if creds_ok.is_some() {
        probe_lambda(env, b, &access).await
    } else {
        Line {
            what: "lambda".into(),
            status: no_creds(),
            took: None,
        }
    });

    // Vault: the login and the top level, when the profile names one.
    if let Some(cfg) = VaultConfig::from_env(env) {
        lines.push(probe_vault(cfg, b, &access, no_creds()).await);
    }

    Report {
        profile: env.profile.clone(),
        lines,
    }
}

/// The `lambda` line: with `LAMBDA_FUNCTIONS`, `GetFunction` of each
/// named function (`GetFunction a, b (LAMBDA_FUNCTIONS): 2 of 2 ok`, a
/// failure naming the function and the permission); else every page of
/// `ListFunctions` (`ListFunctions: N functions`), a refusal a skip.
async fn probe_lambda(env: &CloudEnv, b: &Backends, access: &Access) -> Line {
    let t = Instant::now();
    let status = match lambda::configured_functions(env) {
        Some(names) => {
            let mut failed = Vec::new();
            for n in &names {
                if let Err(e) = b.lambda.get_function(access, n).await {
                    failed.push(format!("{n}: {}", scoped::hint(e, "lambda:GetFunction", n)));
                }
            }
            let what = format!("GetFunction {} (LAMBDA_FUNCTIONS)", names.join(", "));
            let ok = names.len() - failed.len();
            if failed.is_empty() {
                Status::Ok(format!("{what}: {ok} of {} ok", names.len()))
            } else {
                Status::Fail(format!(
                    "{what}: {ok} of {} ok; {}",
                    names.len(),
                    failed.join("; ")
                ))
            }
        }
        None => match lambda::list_all(&*b.lambda, access).await {
            Ok(v) => Status::Ok(format!("ListFunctions: {}", plural(v.len(), "function"))),
            Err(e) if scoped::is_access_denied(&e) => Status::Skip(format!(
                "lambda:ListFunctions denied (name the functions in LAMBDA_FUNCTIONS): {e}"
            )),
            Err(e) => Status::Fail(e),
        },
    };
    Line {
        what: "lambda".into(),
        status,
        took: Some(t.elapsed()),
    }
}

/// The `elasticache` line for a discovery's answer.
fn elasticache_status(env: &CloudEnv, r: &Result<Discovery, String>) -> Status {
    let (own, shared) = elasticache::profile_caches(env);
    let named = own.len() + shared.len();
    match r {
        Ok(d) => match d.all_denied() {
            Some(code) => Status::Skip(if named > 0 {
                format!(
                    "elasticache:Describe* denied: {code} (ELASTICACHE_CACHES lists {})",
                    plural(named, "cache")
                )
            } else {
                format!("elasticache:Describe* denied: {code} (list them in ELASTICACHE_CACHES)")
            }),
            None => Status::Ok(d.summary()),
        },
        Err(e) => Status::Fail(e.clone()),
    }
}

/// The env an `ELASTICACHE_CACHES` row connects with: IAM auth as
/// `VALKEY_USER`, else the cache's first IAM user (none known for a
/// profile entry without the discovery's users and groups: said).
fn aws_env(env: &CloudEnv, row: &AwsRow, d: Option<&Discovery>) -> Result<CloudEnv, String> {
    let users = d.map(|d| d.users.as_slice()).unwrap_or(&[]);
    let user = elasticache::pick_user(env.get("VALKEY_USER"), None, &row.cache, users).ok_or_else(
        || {
            format!(
                "aws cache {}: no IAM user - set VALKEY_USER in the profile",
                row.cache.name
            )
        },
    )?;
    elasticache::to_conn(row, &user).apply(env)
}

/// The Vault login (`auth/<mount>/login`) and `LIST <kv>/metadata/`:
/// `<address> role <role> lease 59m, top level: N entries` (or `not
/// permitted`), else Vault's error. Never a secret read.
async fn probe_vault(
    cfg: Result<VaultConfig, String>,
    b: &Backends,
    access: &Access,
    no_creds: Status,
) -> Line {
    let what = "vault".to_string();
    let cfg = match cfg {
        Ok(c) => c,
        Err(e) => {
            return Line {
                what,
                status: Status::Fail(e),
                took: None,
            };
        }
    };
    if access.creds.is_none() {
        return Line {
            what,
            status: match no_creds {
                Status::Skip(_) => Status::Fail(
                    "Vault's AWS IAM auth needs AWS credentials, and the profile has none".into(),
                ),
                s => s,
            },
            took: None,
        };
    }
    let t = Instant::now();
    let status = match b.vault.token(&cfg, access, false).await {
        Err(e) => Status::Fail(e.text),
        Ok(tok) => {
            let lease = vault::lease_text(tok.left(b.vault.now()));
            let head = format!("{} role {} lease {lease}", cfg.address, cfg.role_label());
            match b.vault.list(&cfg, access, "").await {
                Ok(k) if k.len() == 1 => Status::Ok(format!("{head}, top level: 1 entry")),
                Ok(k) => Status::Ok(format!("{head}, top level: {} entries", k.len())),
                Err(e) if e.forbidden() => Status::Ok(format!(
                    "{head}, top level: not permitted (type an ap number in the view)"
                )),
                Err(e) => Status::Fail(format!("{head}, but {}", e.text)),
            }
        }
    };
    Line {
        what,
        status,
        took: Some(t.elapsed()),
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

    /// Plan test 4: the vault line - the login and the top level, never
    /// a secret read, never the token or a value; a refusal said.
    #[test]
    fn the_vault_line_logs_in_and_lists_the_top_level() {
        use crate::mock::{VAULT_SECRET, VaultState, vault_env, vault_fake};
        let f = vault_fake(VaultState::sample());
        let m = Mocks::sample();
        let env = vault_env("dev", &f.address);
        let r = rt().block_on(run(
            &env,
            &m.backends(),
            &CredCache::new(),
            SystemTime::now(),
        ));
        let text = untimed(&r.render());
        assert!(
            text.contains(&format!(
                "vault        ok    {} role 111111111111_reader lease 59m, top level: 2 entries\n",
                f.address
            )),
            "{text}"
        );
        assert_eq!(r.exit_code(), 0, "{text}");
        assert_eq!(
            f.lines(),
            vec!["POST /v1/auth/aws/login", "GET /v1/kv2/metadata/?list=true"],
            "no secret is read"
        );
        for bad in [VAULT_SECRET, "hvs.", "mock-secret-do-not-show"] {
            assert!(!text.contains(bad), "{bad}: {text}");
        }
        // The top level refused: still ok, and said.
        let mut st = VaultState::sample();
        st.top_forbidden = true;
        let f = vault_fake(st);
        let r = rt().block_on(run(
            &vault_env("dev", &f.address),
            &m.backends(),
            &CredCache::new(),
            SystemTime::now(),
        ));
        let text = untimed(&r.render());
        assert!(text.contains("top level: not permitted"), "{text}");
        // A login the mount refuses: Vault's error, and the check fails.
        let mut st = VaultState::sample();
        st.server_id = Some("vault.example".into());
        let f = vault_fake(st);
        let r = rt().block_on(run(
            &vault_env("dev", &f.address),
            &m.backends(),
            &CredCache::new(),
            SystemTime::now(),
        ));
        let text = untimed(&r.render());
        assert!(
            text.contains(
                "vault        fail: vault login 400 (auth/aws, role 111111111111_reader): missing header \"X-Vault-AWS-IAM-Server-ID\""
            ),
            "{text}"
        );
        assert_eq!(r.exit_code(), 1);
        // No VAULT_ADDRESS: no vault line at all.
        let r = rt().block_on(run(
            &configured_env("dev"),
            &m.backends(),
            &CredCache::new(),
            SystemTime::now(),
        ));
        assert!(!r.render().contains("vault "), "{}", r.render());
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
             elasticache  ok    DescribeServerlessCaches: 0, DescribeReplicationGroups: 0, DescribeUsers: 0 (0 iam)\n\
             valkey       ok    PING: PONG, valkey 8.0.0\n\
             lambda       ok    ListFunctions: 3 functions\n\
             result: ok"
        );
        assert!(text.contains(" ms)\n"), "timed: {text}");
        assert!(
            !text.contains("mock-secret") && !text.contains("AKIAMOCK"),
            "{text}"
        );
        assert!(m.kv.calls.lock().unwrap().iter().any(|c| c == "PING"));
    }

    /// Plan test 4: the `elasticache` line - the three describes, counts
    /// only; all refused is a skip naming the code (and the profile's
    /// entries); another error fails. An `ELASTICACHE_CACHES` entry is a
    /// Valkey connection (`--valkey <name>`), signed as `VALKEY_USER`.
    #[test]
    fn the_elasticache_line_counts_and_says_a_refusal() {
        use crate::mock::MockElastiCache;
        let m = Mocks {
            ec: Arc::new(MockElastiCache::sample()),
            ..Mocks::sample()
        };
        let go = |m: &Mocks, env: &CloudEnv, pick: ValkeyPick| {
            untimed(
                &rt()
                    .block_on(run_with(
                        env,
                        &m.backends(),
                        &CredCache::new(),
                        SystemTime::now(),
                        &[],
                        &pick,
                    ))
                    .render(),
            )
        };
        let t = go(&m, &configured_env("dev"), ValkeyPick::Default);
        assert!(
            t.contains("elasticache  ok    DescribeServerlessCaches: 1, DescribeReplicationGroups: 2, DescribeUsers: 3 (2 iam)\n"),
            "{t}"
        );
        assert_eq!(m.ec.calls().len(), 3);
        // Refused: a skip, and the check still passes.
        let denied = Mocks {
            ec: Arc::new(MockElastiCache {
                deny: vec![elasticache::SERVERLESS, elasticache::GROUPS],
                ..MockElastiCache::sample()
            }),
            ..Mocks::sample()
        };
        let env = configured_env("dev").with_overrides(
            &["VALKEY_URL"],
            vec![
                (
                    "ELASTICACHE_CACHES".into(),
                    "orders=clustercfg.orders.abc.use1.cache.amazonaws.com".into(),
                ),
                ("VALKEY_USER".into(), "app".into()),
            ],
        );
        let r = rt().block_on(run_with(
            &env,
            &denied.backends(),
            &CredCache::new(),
            SystemTime::now(),
            &[],
            &ValkeyPick::Named("orders".into()),
        ));
        let t = untimed(&r.render());
        assert!(
            t.contains("elasticache  skip: elasticache:Describe* denied: AccessDenied (ELASTICACHE_CACHES lists 1 cache)\n"),
            "{t}"
        );
        assert!(t.contains("valkey       ok    PING: PONG"), "{t}");
        assert_eq!(
            denied.kv.targets.lock().unwrap().last().unwrap(),
            "rediss://clustercfg.orders.abc.use1.cache.amazonaws.com:6379 (iam) creds"
        );
        assert_eq!(r.exit_code(), 0, "{t}");
        // The default pick with no stored connection: the first entry.
        let t = go(&denied, &env, ValkeyPick::Default);
        assert!(t.contains("valkey       ok"), "{t}");
        // No user anywhere: said.
        let nouser = env.with_overrides(&["VALKEY_USER"], vec![]);
        let t = go(&denied, &nouser, ValkeyPick::Named("orders".into()));
        assert!(
            t.contains(
                "valkey       fail: aws cache orders: no IAM user - set VALKEY_USER in the profile"
            ),
            "{t}"
        );
        // Another error fails the check.
        let down = Mocks {
            ec: Arc::new(MockElastiCache::sample()),
            ..Mocks::sample()
        };
        down.ec.set_down(Some("elasticache: error sending request"));
        let r = rt().block_on(run(
            &configured_env("dev"),
            &down.backends(),
            &CredCache::new(),
            SystemTime::now(),
        ));
        assert!(
            untimed(&r.render())
                .contains("elasticache  fail: elasticache: error sending request\n")
        );
        assert_eq!(r.exit_code(), 1);
        // Nothing secret printed.
        assert!(!t.contains("mock-secret") && !t.contains("AKIAMOCK"), "{t}");
    }

    /// Plan test: the `lambda` line - `ListFunctions` counted (every
    /// page), `LAMBDA_FUNCTIONS` probed with `GetFunction` each (no
    /// list), a missing one failing with the permission hint; a refused
    /// `ListFunctions` a skip naming `LAMBDA_FUNCTIONS`, another error a
    /// failure; no credentials, the AWS skip.
    #[test]
    fn the_lambda_line_lists_or_gets_the_named_functions() {
        use crate::mock::MockLambda;
        let go = |l: MockLambda, env: &CloudEnv| {
            let m = Mocks {
                lambda: Arc::new(l),
                ..Mocks::sample()
            };
            let r = rt().block_on(run(
                env,
                &m.backends(),
                &CredCache::new(),
                SystemTime::now(),
            ));
            (untimed(&r.render()), r.exit_code(), m.lambda.calls())
        };
        let (t, code, calls) = go(
            MockLambda {
                page: 2,
                ..MockLambda::sample()
            },
            &configured_env("dev"),
        );
        assert!(
            t.contains("lambda       ok    ListFunctions: 3 functions\n"),
            "{t}"
        );
        assert_eq!(code, 0);
        assert_eq!(calls, ["ListFunctions -", "ListFunctions 2"], "paged");

        let named = configured_env("dev").with_overrides(
            &[],
            vec![("LAMBDA_FUNCTIONS".into(), "orders-api, thumbnailer".into())],
        );
        let (t, code, calls) = go(MockLambda::sample(), &named);
        assert!(
            t.contains("lambda       ok    GetFunction orders-api, thumbnailer (LAMBDA_FUNCTIONS): 2 of 2 ok\n"),
            "{t}"
        );
        assert_eq!(code, 0);
        assert_eq!(calls, ["GetFunction orders-api", "GetFunction thumbnailer"]);
        let missing = configured_env("dev").with_overrides(
            &[],
            vec![("LAMBDA_FUNCTIONS".into(), "orders-api,gone".into())],
        );
        let (t, code, _) = go(MockLambda::sample(), &missing);
        assert!(
            t.contains("lambda       fail: GetFunction orders-api, gone (LAMBDA_FUNCTIONS): 1 of 2 ok; gone: lambda 404 GetFunction: ResourceNotFoundException: Function not found: gone"),
            "{t}"
        );
        assert_eq!(code, 1);

        let (t, code, _) = go(
            MockLambda {
                deny: vec!["ListFunctions"],
                ..MockLambda::sample()
            },
            &configured_env("dev"),
        );
        assert!(
            t.contains("lambda       skip: lambda:ListFunctions denied (name the functions in LAMBDA_FUNCTIONS): lambda 403 ListFunctions: AccessDeniedException"),
            "{t}"
        );
        assert_eq!(code, 0, "a refusal does not fail the check");
        let down = MockLambda::sample();
        down.set_down(Some("lambda: error sending request"));
        let (t, code, _) = go(down, &configured_env("dev"));
        assert!(
            t.contains("lambda       fail: lambda: error sending request\n"),
            "{t}"
        );
        assert_eq!(code, 1);

        let (t, _, calls) = go(
            MockLambda::sample(),
            &CloudEnv::new(
                "kv",
                vec![("VALKEY_URL".into(), "redis://h:6379".into())],
                vec![],
            ),
        );
        assert!(
            t.contains("lambda       skip: no AWS credentials in the profile"),
            "{t}"
        );
        assert!(calls.is_empty());
        assert!(
            !t.contains("mock-secret") && !t.contains("lambda-secret"),
            "{t}"
        );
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
        assert!(t.contains("credentials  skip: not configured: set CLOUD_LOGIN_URL (your Ping SSO URL) + CLOUD_USER + CLOUD_PASSWORD, or CLOUD_LOGIN_CMD (a login command), or AWS_ACCESS_KEY_ID + AWS_SECRET_ACCESS_KEY (static keys)"), "{t}");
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
            t.contains("valkey       skip: not configured (no connection: n in the Cloud tab"),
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

        // The Ping login is named `ping (CLOUD_LOGIN_URL)`; a missing
        // password is said before anything is sent.
        let ping = CloudEnv::new(
            "work",
            vec![
                (
                    "CLOUD_LOGIN_URL".into(),
                    "https://sso.example/idp/startSSO.ping".into(),
                ),
                ("CLOUD_USER".into(), "me".into()),
                ("AWS_REGION".into(), "eu-west-1".into()),
            ],
            vec![],
        );
        let t = untimed(
            &rt()
                .block_on(run(
                    &ping,
                    &m.backends(),
                    &CredCache::new(),
                    SystemTime::now(),
                ))
                .render(),
        );
        assert!(
            t.contains("credentials  fail: ping (CLOUD_LOGIN_URL) - not configured: set CLOUD_PASSWORD in the profile (CLOUD_LOGIN_URL uses it)"),
            "{t}"
        );
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_900_000_000);
        let c = Creds {
            access_key_id: "A".into(),
            secret_access_key: "S".into(),
            session_token: Some("T".into()),
            region: "r".into(),
            expires_at: Some(at),
            kind: CredKind::Token,
            stored: false,
        };
        let src = crate::auth::source_for(&ping).unwrap();
        assert_eq!(
            cred_detail(&src.label(), &c, at - Duration::from_secs(54 * 60 + 5)),
            "ping (CLOUD_LOGIN_URL), expires 2030-03-17T17:46:40Z (54m left)"
        );
    }

    /// Stored connections: the default is the profile's own, else the
    /// first stored one; `Named` picks one (`aws` + IAM signs with the profile's
    /// credentials); `All` probes each on its own line; an unknown name
    /// fails.
    #[test]
    fn valkey_connections_are_checked_by_pick() {
        use crate::connections::{ConnAuth, ValkeyConn};
        let m = Mocks::sample();
        let conns = vec![
            ValkeyConn::from_url("a-local", "redis://127.0.0.1:7000", ConnAuth::Manual).unwrap(),
            ValkeyConn {
                iam: true,
                ..ValkeyConn::from_url("b-prod", "rediss://app@cache-1.x:6380", ConnAuth::Aws)
                    .unwrap()
            },
            ValkeyConn::from_url("c-tok", "rediss://:tok@cache-2.x:6379", ConnAuth::Aws).unwrap(),
        ];
        let go = |env: &CloudEnv, pick: ValkeyPick| {
            untimed(
                &rt()
                    .block_on(run_with(
                        env,
                        &m.backends(),
                        &CredCache::new(),
                        SystemTime::now(),
                        &conns,
                        &pick,
                    ))
                    .render(),
            )
        };
        // The profile names one: it is the default.
        let t = go(&configured_env("dev"), ValkeyPick::Default);
        assert!(t.contains("valkey       ok    PING: PONG"), "{t}");
        assert_eq!(
            m.kv.targets.lock().unwrap().last().unwrap(),
            "redis://mock.invalid:6379 creds"
        );
        // It names none: the first stored one.
        let no_valkey = CloudEnv::new(
            "kv",
            vec![("AWS_REGION".into(), "us-east-1".into())],
            vec![],
        );
        let t = go(&no_valkey, ValkeyPick::Default);
        assert!(t.contains("valkey       ok"), "{t}");
        assert_eq!(
            m.kv.targets.lock().unwrap().last().unwrap(),
            "redis://127.0.0.1:7000 nocreds"
        );
        // Named, an `aws` one with a password: TLS + AUTH, no credentials
        // needed (it works without any).
        let t = go(&no_valkey, ValkeyPick::Named("c-tok".into()));
        assert!(t.contains("valkey       ok"), "{t}");
        assert_eq!(
            m.kv.targets.lock().unwrap().last().unwrap(),
            "rediss://cache-2.x:6379 (password) nocreds"
        );
        // Named, an `aws` IAM one: the IAM target with the profile's keys.
        let t = go(&configured_env("dev"), ValkeyPick::Named("B-PROD".into()));
        assert!(t.contains("valkey       ok"), "{t}");
        assert_eq!(
            m.kv.targets.lock().unwrap().last().unwrap(),
            "rediss://cache-1.x:6380 (iam) creds"
        );
        // ... without credentials it fails, saying why.
        let t = go(&no_valkey, ValkeyPick::Named("b-prod".into()));
        assert!(
            t.contains("valkey       fail: IAM auth needs AWS credentials"),
            "{t}"
        );
        // All: one line each, the profile's first.
        let t = go(&configured_env("dev"), ValkeyPick::All);
        for l in [
            "valkey:profile ok",
            "valkey:a-local ok",
            "valkey:b-prod ok",
            "valkey:c-tok ok",
        ] {
            assert!(t.contains(l), "{l}: {t}");
        }
        let t = go(&configured_env("dev"), ValkeyPick::Named("nope".into()));
        assert!(t.contains("fail: no Valkey connection `nope`"), "{t}");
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

    /// `S3_BUCKETS` / `DYNAMODB_TABLES` set: the first configured bucket
    /// (`ListObjectsV2`, one key) and table (`DescribeTable`) are probed
    /// instead of the account-wide lists, and the lines say so; a refusal
    /// names the code, the request id and the permission.
    #[test]
    fn configured_resources_are_probed_instead_of_the_lists() {
        let m = Mocks::sample();
        let env = configured_env("dev").with_overrides(
            &[],
            vec![
                ("S3_BUCKETS".into(), "s3://logs/, assets".into()),
                ("DYNAMODB_TABLES".into(), "users".into()),
            ],
        );
        let r = rt().block_on(run(
            &env,
            &m.backends(),
            &CredCache::new(),
            SystemTime::now(),
        ));
        let t = untimed(&r.render());
        assert!(
            t.contains(
                "s3           ok    ListObjectsV2 s3://logs (S3_BUCKETS, first of 2): 1 key\n"
            ),
            "{t}"
        );
        assert!(
            t.contains(
                "dynamodb     ok    DescribeTable users (DYNAMODB_TABLES, first of 1): ACTIVE, 3 items\n"
            ),
            "{t}"
        );
        assert_eq!(r.exit_code(), 0);
        let s3 = m.s3.calls.lock().unwrap().clone();
        assert_eq!(s3, ["List logs "], "one probe, no ListBuckets");
        let ddb = m.ddb.calls.lock().unwrap().clone();
        assert_eq!(ddb, ["DescribeTable users"], "no ListTables");

        // A scoped role refused on the bucket / table.
        let down = Arc::new(Down::new(
            "s3 403 GET /logs/: AccessDenied: Access Denied (request id REQ1)",
        ));
        let b = Backends {
            kv: m.kv.clone(),
            s3: down.clone(),
            ddb: down.clone(),
            lists: Default::default(),
            vault: Default::default(),
            ec: Arc::new(crate::mock::MockElastiCache::default()),
            aws: Default::default(),
            lambda: Arc::new(crate::mock::MockLambda::default()),
        };
        let r = rt().block_on(run(&env, &b, &CredCache::new(), SystemTime::now()));
        let t = untimed(&r.render());
        assert!(
            t.contains("s3           fail: ListObjectsV2 s3://logs (S3_BUCKETS, first of 2): s3 403 GET /logs/: AccessDenied: Access Denied (request id REQ1) - hint: the role needs s3:ListBucket on logs"),
            "{t}"
        );
        assert!(
            t.contains("dynamodb     fail: DescribeTable users (DYNAMODB_TABLES, first of 1): ")
                && t.contains("needs dynamodb:DescribeTable on users"),
            "{t}"
        );
        assert_eq!(r.exit_code(), 1);
        assert!(!t.contains("mock-secret"), "{t}");
    }
}
