//! Resource-scoped browsing: a role that may read some buckets / tables
//! but not list the account's still browses the ones it knows.
//!
//! **A profile that names its buckets or tables never lists them.** The
//! one resolver is [`named_buckets`] / [`named_tables`]; every caller -
//! the Cloud tab's panes and the Adapt discovery (through
//! [`list_buckets`] / [`list_tables`]), `kludge cloud check`, `kl cloud
//! s3 ls` / `ddb ls` and the shell completion - goes through it.
//!
//! - **S3**: `S3_BUCKETS` (comma- or newline-separated; an `s3://` prefix
//!   and a trailing `/` are dropped) is the bucket list; else
//!   `AWS_S3_BUCKET_PREFIXES`, each prefix becoming
//!   `<prefix>-<account>-<region>` (account: the first of
//!   `AWS_S3_ACCOUNT`, `AWS_SAML_ACCOUNT`, `CLOUD_ACCOUNT`; region:
//!   `AWS_S3_REGION`, else `us-east-1`) - a prefix that cannot expand (no
//!   account) is the error, still without a listing. Only with neither
//!   key set does `ListBuckets` run; refused, its error names both keys.
//! - **DynamoDB**: `DYNAMODB_TABLES`, else the legacy
//!   `AWS_DYNAMODB_TABLES`, is the table list. Only with neither does
//!   `ListTables` run; refused, its error names both keys.
//!
//! A list that came from the profile is `configured` (the pane header
//! says so). Opening a bucket / object / table that then fails with
//! `AccessDenied` gets a one-line hint naming the permission ([`hint`]).

use crate::Backends;
use crate::auth::CloudEnv;
use crate::aws::{Access, CloudResult};
use crate::dynamo::TablesPage;
use crate::s3::Bucket;

/// The account keys a bucket prefix expands with, in priority order.
pub const ACCOUNT_KEYS: [&str; 3] = ["AWS_S3_ACCOUNT", "AWS_SAML_ACCOUNT", "CLOUD_ACCOUNT"];

/// The region a bucket prefix expands with when `AWS_S3_REGION` is unset.
pub const DEFAULT_PREFIX_REGION: &str = "us-east-1";

/// `ListTables` pages one listing reads at most.
const TABLE_PAGES: usize = 20;

/// The names in a comma- or newline-separated list: trimmed, empty ones
/// and repeats dropped, order kept.
pub fn split_names(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for n in text.split([',', '\n', '\r']).map(str::trim) {
        if !n.is_empty() && !out.iter().any(|o| o == n) {
            out.push(n.to_string());
        }
    }
    out
}

/// A bucket name as typed (`s3://logs/`, `logs/`) -> `logs`.
pub fn bucket_name(s: &str) -> String {
    let s = s.trim();
    let s = s.strip_prefix("s3://").unwrap_or(s);
    s.trim_matches('/').to_string()
}

/// `S3_BUCKETS` as bucket names (`None` when unset or empty).
pub fn configured_buckets(env: &CloudEnv) -> Option<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for b in split_names(env.get("S3_BUCKETS")?)
        .iter()
        .map(|b| bucket_name(b))
    {
        if !b.is_empty() && !out.contains(&b) {
            out.push(b);
        }
    }
    (!out.is_empty()).then_some(out)
}

/// `DYNAMODB_TABLES` as table names (`None` when unset or empty).
pub fn configured_tables(env: &CloudEnv) -> Option<Vec<String>> {
    let t = split_names(env.get("DYNAMODB_TABLES")?);
    (!t.is_empty()).then_some(t)
}

/// The account the bucket prefixes expand with: the first set of
/// [`ACCOUNT_KEYS`], dashes and spaces dropped.
pub fn prefix_account(env: &CloudEnv) -> Option<String> {
    ACCOUNT_KEYS
        .iter()
        .find_map(|k| env.get(k))
        .map(|a| a.chars().filter(|c| !matches!(c, '-' | ' ')).collect())
}

/// `AWS_S3_BUCKET_PREFIXES` expanded to bucket names, `None` when unset;
/// an error names the missing account keys.
pub fn prefix_buckets(env: &CloudEnv) -> Option<Result<Vec<String>, String>> {
    let prefixes = split_names(env.get("AWS_S3_BUCKET_PREFIXES")?);
    if prefixes.is_empty() {
        return None;
    }
    let Some(account) = prefix_account(env) else {
        return Some(Err(format!(
            "AWS_S3_BUCKET_PREFIXES needs an account: set one of {}",
            ACCOUNT_KEYS.join(", ")
        )));
    };
    let region = env.get("AWS_S3_REGION").unwrap_or(DEFAULT_PREFIX_REGION);
    Some(Ok(prefixes
        .iter()
        .map(|p| {
            let p = bucket_name(p);
            format!("{}-{account}-{region}", p.trim_end_matches('-'))
        })
        .collect()))
}

/// A list the profile names, and the key that named it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    pub names: Vec<String>,
    /// `S3_BUCKETS`, `AWS_S3_BUCKET_PREFIXES`, `DYNAMODB_TABLES` or
    /// `AWS_DYNAMODB_TABLES`.
    pub key: &'static str,
}

/// The buckets the profile names: `S3_BUCKETS`, else
/// `AWS_S3_BUCKET_PREFIXES` expanded (an error when a prefix cannot
/// expand). `None` = neither is set: only then may `ListBuckets` run.
pub fn named_buckets(env: &CloudEnv) -> Option<Result<Named, String>> {
    if let Some(names) = configured_buckets(env) {
        return Some(Ok(Named {
            names,
            key: "S3_BUCKETS",
        }));
    }
    prefix_buckets(env).map(|r| {
        r.map(|names| Named {
            names,
            key: "AWS_S3_BUCKET_PREFIXES",
        })
    })
}

/// The tables the profile names: `DYNAMODB_TABLES`, else the legacy
/// `AWS_DYNAMODB_TABLES`. `None` = neither is set: only then may
/// `ListTables` run.
pub fn named_tables(env: &CloudEnv) -> Option<Named> {
    if let Some(names) = configured_tables(env) {
        return Some(Named {
            names,
            key: "DYNAMODB_TABLES",
        });
    }
    let legacy = split_names(env.get("AWS_DYNAMODB_TABLES")?);
    (!legacy.is_empty()).then_some(Named {
        names: legacy,
        key: "AWS_DYNAMODB_TABLES",
    })
}

/// A refused `ListBuckets`' error plus where a scoped role names its
/// buckets (any other error as is).
pub fn bucket_listing_error(e: String) -> String {
    if is_access_denied(&e) {
        format!(
            "{e} - hint: a role that cannot list buckets can name them in S3_BUCKETS or AWS_S3_BUCKET_PREFIXES"
        )
    } else {
        e
    }
}

/// A refused `ListTables`' error plus where a scoped role names its
/// tables (any other error as is).
pub fn table_listing_error(e: String) -> String {
    if is_access_denied(&e) {
        format!(
            "{e} - hint: a role that cannot list tables can name them in DYNAMODB_TABLES or AWS_DYNAMODB_TABLES"
        )
    } else {
        e
    }
}

/// Is `err` an AWS access refusal (`AccessDenied`,
/// `AccessDeniedException`, an S3 403)?
pub fn is_access_denied(err: &str) -> bool {
    err.contains("AccessDenied") || err.starts_with("s3 403 ")
}

/// `err` plus, when it is an access refusal, a hint naming the
/// permission `resource` needs (`s3:ListBucket`, `s3:GetObject`,
/// `dynamodb:Scan`).
pub fn hint(err: String, permission: &str, resource: &str) -> String {
    if is_access_denied(&err) {
        format!("{err} - hint: the role needs {permission} on {resource}")
    } else {
        err
    }
}

fn buckets_of(names: Vec<String>) -> Vec<Bucket> {
    names
        .into_iter()
        .map(|name| Bucket {
            name,
            created: String::new(),
        })
        .collect()
}

/// The bucket list for `a`'s profile and whether it came from the
/// profile ([`named_buckets`]; `ListBuckets` only when it names none).
pub async fn list_buckets(b: &Backends, a: &Access) -> CloudResult<(Vec<Bucket>, bool)> {
    match named_buckets(&a.env) {
        Some(Ok(n)) => Ok((buckets_of(n.names), true)),
        Some(Err(why)) => Err(why),
        None => {
            b.s3.list_buckets(a)
                .await
                .map(|v| (v, false))
                .map_err(bucket_listing_error)
        }
    }
}

/// The table list for `a`'s profile and whether it came from the
/// profile ([`named_tables`]; `ListTables` only when it names none).
pub async fn list_tables(b: &Backends, a: &Access) -> CloudResult<(TablesPage, bool)> {
    if let Some(n) = named_tables(&a.env) {
        return Ok((
            TablesPage {
                names: n.names,
                next: None,
            },
            true,
        ));
    }
    let mut all = TablesPage::default();
    let mut start: Option<String> = None;
    for _ in 0..TABLE_PAGES {
        let p = b
            .ddb
            .list_tables(a, start.as_deref())
            .await
            .map_err(table_listing_error)?;
        all.names.extend(p.names);
        start = p.next;
        if start.is_none() {
            break;
        }
    }
    all.next = start;
    Ok((all, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{Down, MockDynamo, MockKv, MockS3, configured_env};
    use std::sync::Arc;

    fn env_with(extra: &[(&str, &str)]) -> CloudEnv {
        let base = configured_env("dev");
        let add = extra
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        base.with_overrides(&[], add)
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    fn calls(m: &std::sync::Mutex<Vec<String>>) -> Vec<String> {
        m.lock().unwrap().clone()
    }

    #[test]
    fn bucket_lists_parse() {
        let env = env_with(&[("S3_BUCKETS", " s3://logs/ ,assets\nbackups/\r\n,, logs ")]);
        assert_eq!(
            configured_buckets(&env).unwrap(),
            vec!["logs", "assets", "backups"]
        );
        assert_eq!(
            configured_buckets(&env_with(&[("S3_BUCKETS", " , ")])),
            None
        );
        assert_eq!(configured_buckets(&env_with(&[])), None);
        let env = env_with(&[("DYNAMODB_TABLES", "users,\norders , users")]);
        assert_eq!(configured_tables(&env).unwrap(), vec!["users", "orders"]);
    }

    /// The prefixes expand with each account key in priority order and
    /// `AWS_S3_REGION`, else `us-east-1`.
    #[test]
    fn prefixes_expand_with_the_account_and_region() {
        let p = ("AWS_S3_BUCKET_PREFIXES", "app-logs, s3://data-");
        // CLOUD_ACCOUNT alone (lowest priority), the default region.
        let env = env_with(&[p, ("CLOUD_ACCOUNT", "1111-2222-3333")]);
        assert_eq!(
            prefix_buckets(&env).unwrap().unwrap(),
            vec![
                "app-logs-111122223333-us-east-1",
                "data-111122223333-us-east-1"
            ]
        );
        // AWS_SAML_ACCOUNT beats CLOUD_ACCOUNT.
        let env = env_with(&[p, ("CLOUD_ACCOUNT", "1"), ("AWS_SAML_ACCOUNT", "2")]);
        assert_eq!(
            prefix_buckets(&env).unwrap().unwrap()[0],
            "app-logs-2-us-east-1"
        );
        // AWS_S3_ACCOUNT beats both; AWS_S3_REGION is the region.
        let env = env_with(&[
            p,
            ("CLOUD_ACCOUNT", "1"),
            ("AWS_SAML_ACCOUNT", "2"),
            ("AWS_S3_ACCOUNT", "3"),
            ("AWS_S3_REGION", "eu-west-1"),
        ]);
        assert_eq!(
            prefix_buckets(&env).unwrap().unwrap(),
            vec!["app-logs-3-eu-west-1", "data-3-eu-west-1"]
        );
        // No account: an error naming the keys; no prefixes: none.
        let e = prefix_buckets(&env_with(&[p])).unwrap().unwrap_err();
        assert!(
            e.contains("AWS_S3_ACCOUNT, AWS_SAML_ACCOUNT, CLOUD_ACCOUNT"),
            "{e}"
        );
        assert!(prefix_buckets(&env_with(&[])).is_none());
    }

    fn mock_backends() -> (Backends, Arc<MockS3>, Arc<MockDynamo>) {
        let s3 = Arc::new(MockS3::sample());
        let ddb = Arc::new(MockDynamo::sample());
        let b = Backends {
            kv: Arc::new(MockKv::sample()),
            s3: s3.clone(),
            ddb: ddb.clone(),
            lists: Default::default(),
            vault: Default::default(),
            once: Default::default(),
            lambda: Arc::new(crate::mock::MockLambda::default()),
        };
        (b, s3, ddb)
    }

    /// Each of the four keys is the list, named by the resolver: the
    /// account-wide listing is never called (the mocks record every call).
    #[test]
    fn every_naming_key_skips_the_listing() {
        let cases: &[(&[(&str, &str)], &str, &[&str])] = &[
            (
                &[("S3_BUCKETS", "s3://scoped-a/,scoped-b")],
                "S3_BUCKETS",
                &["scoped-a", "scoped-b"],
            ),
            (
                &[
                    ("AWS_S3_BUCKET_PREFIXES", "app"),
                    ("AWS_SAML_ACCOUNT", "123"),
                ],
                "AWS_S3_BUCKET_PREFIXES",
                &["app-123-us-east-1"],
            ),
            (
                // S3_BUCKETS wins over the prefixes.
                &[
                    ("S3_BUCKETS", "named"),
                    ("AWS_S3_BUCKET_PREFIXES", "app"),
                    ("AWS_SAML_ACCOUNT", "123"),
                ],
                "S3_BUCKETS",
                &["named"],
            ),
        ];
        for (vars, key, want) in cases {
            let (b, s3, ddb) = mock_backends();
            let a = Access {
                env: env_with(vars),
                creds: None,
            };
            let n = named_buckets(&a.env).unwrap().unwrap();
            assert_eq!(
                (n.key, n.names.as_slice()),
                (
                    *key,
                    &want.iter().map(|s| s.to_string()).collect::<Vec<_>>()[..]
                )
            );
            let (buckets, configured) = rt().block_on(list_buckets(&b, &a)).unwrap();
            assert!(configured, "{key}");
            let names: Vec<&str> = buckets.iter().map(|b| b.name.as_str()).collect();
            assert_eq!(names, *want);
            assert!(calls(&s3.calls).is_empty(), "{key}: {:?}", calls(&s3.calls));
            assert!(calls(&ddb.calls).is_empty());
        }
        let cases: &[(&[(&str, &str)], &str, &[&str])] = &[
            (
                &[("DYNAMODB_TABLES", "t1\nt2")],
                "DYNAMODB_TABLES",
                &["t1", "t2"],
            ),
            (
                &[("AWS_DYNAMODB_TABLES", "legacy-1,legacy-2")],
                "AWS_DYNAMODB_TABLES",
                &["legacy-1", "legacy-2"],
            ),
            (
                &[
                    ("DYNAMODB_TABLES", "t1"),
                    ("AWS_DYNAMODB_TABLES", "legacy-1"),
                ],
                "DYNAMODB_TABLES",
                &["t1"],
            ),
        ];
        for (vars, key, want) in cases {
            let (b, s3, ddb) = mock_backends();
            let a = Access {
                env: env_with(vars),
                creds: None,
            };
            assert_eq!(named_tables(&a.env).unwrap().key, *key);
            let (tables, configured) = rt().block_on(list_tables(&b, &a)).unwrap();
            assert!(configured, "{key}");
            assert_eq!(tables.names, *want);
            assert!(
                calls(&ddb.calls).is_empty(),
                "{key}: {:?}",
                calls(&ddb.calls)
            );
            assert!(calls(&s3.calls).is_empty());
        }

        // None of them: the listing, not configured.
        let (b, s3, ddb) = mock_backends();
        let a = Access {
            env: env_with(&[]),
            creds: None,
        };
        assert!(named_buckets(&a.env).is_none() && named_tables(&a.env).is_none());
        let (buckets, configured) = rt().block_on(list_buckets(&b, &a)).unwrap();
        assert!(!configured && buckets.len() == 2);
        let (tables, configured) = rt().block_on(list_tables(&b, &a)).unwrap();
        assert!(!configured && tables.names.len() == 2);
        assert_eq!(calls(&s3.calls), ["ListBuckets"]);
        assert_eq!(calls(&ddb.calls), ["ListTables"]);
    }

    /// A prefix with no account is the error - and still no listing. A
    /// refused listing (nothing named) names both keys; any other failure
    /// is shown as is.
    #[test]
    fn a_bad_prefix_is_the_error_and_a_refusal_names_both_keys() {
        let denied = |msg: &str| {
            let d = Arc::new(Down::new(msg));
            (
                Backends {
                    kv: Arc::new(MockKv::sample()),
                    s3: d.clone(),
                    ddb: d.clone(),
                    lists: Default::default(),
                    vault: Default::default(),
                    once: Default::default(),
                    lambda: Arc::new(crate::mock::MockLambda::default()),
                },
                d,
            )
        };
        let (b, d) = denied("s3 403 GET /: AccessDenied: Access Denied (request id R1)");
        let a = Access {
            env: env_with(&[("AWS_S3_BUCKET_PREFIXES", "app")]),
            creds: None,
        };
        let e = rt().block_on(list_buckets(&b, &a)).unwrap_err();
        assert!(e.contains("AWS_S3_BUCKET_PREFIXES needs an account"), "{e}");
        assert!(calls(&d.calls).is_empty(), "{:?}", calls(&d.calls));

        let none = Access {
            env: env_with(&[]),
            creds: None,
        };
        let e = rt().block_on(list_buckets(&b, &none)).unwrap_err();
        assert!(
            e.contains("AccessDenied") && e.contains("S3_BUCKETS or AWS_S3_BUCKET_PREFIXES"),
            "{e}"
        );
        let e = rt().block_on(list_tables(&b, &none)).unwrap_err();
        assert!(e.contains("DYNAMODB_TABLES or AWS_DYNAMODB_TABLES"), "{e}");
        assert_eq!(calls(&d.calls).len(), 2, "one listing each was tried");

        // Another failure: shown as is.
        let (b, _) = denied("s3 500 GET /: InternalError: boom");
        let e = rt().block_on(list_buckets(&b, &none)).unwrap_err();
        assert_eq!(e, "s3 500 GET /: InternalError: boom");
        let e = rt().block_on(list_tables(&b, &none)).unwrap_err();
        assert_eq!(e, "s3 500 GET /: InternalError: boom");
    }

    #[test]
    fn hints_name_the_permission_on_a_refusal_only() {
        assert_eq!(
            hint(
                "s3 403 GET /logs/: AccessDenied: Access Denied (request id R)".into(),
                "s3:ListBucket",
                "logs"
            ),
            "s3 403 GET /logs/: AccessDenied: Access Denied (request id R) - hint: the role needs s3:ListBucket on logs"
        );
        assert_eq!(
            hint("s3 404 GET /: NoSuchBucket: x".into(), "s3:ListBucket", "b"),
            "s3 404 GET /: NoSuchBucket: x"
        );
        assert!(
            hint(
                "dynamodb 400 Scan: AccessDeniedException: no".into(),
                "dynamodb:Scan",
                "t"
            )
            .ends_with("needs dynamodb:Scan on t")
        );
    }
}
