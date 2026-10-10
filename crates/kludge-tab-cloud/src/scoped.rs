//! Resource-scoped browsing: a role that may read some buckets / tables
//! but not list the account's still browses the ones it knows.
//!
//! - **S3**: `S3_BUCKETS` (comma- or newline-separated; an `s3://` prefix
//!   and a trailing `/` are dropped) is the bucket list - `ListBuckets`
//!   is never called. Without it `ListBuckets` runs; when that is
//!   `AccessDenied` and `AWS_S3_BUCKET_PREFIXES` is set, each prefix
//!   becomes `<prefix>-<account>-<region>` (account: the first of
//!   `AWS_S3_ACCOUNT`, `AWS_SAML_ACCOUNT`, `CLOUD_ACCOUNT`; region:
//!   `AWS_S3_REGION`, else `us-east-1`). Any other failure is shown as is.
//! - **DynamoDB**: `DYNAMODB_TABLES` is the table list (no `ListTables`);
//!   without it, an `AccessDenied` `ListTables` falls back to the legacy
//!   `AWS_DYNAMODB_TABLES`.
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
/// profile (`S3_BUCKETS`, or the prefixes after an `AccessDenied`).
pub async fn list_buckets(b: &Backends, a: &Access) -> CloudResult<(Vec<Bucket>, bool)> {
    if let Some(names) = configured_buckets(&a.env) {
        return Ok((buckets_of(names), true));
    }
    match b.s3.list_buckets(a).await {
        Ok(v) => Ok((v, false)),
        Err(e) if is_access_denied(&e) => match prefix_buckets(&a.env) {
            Some(Ok(names)) => Ok((buckets_of(names), true)),
            Some(Err(why)) => Err(format!("{e} ({why})")),
            None => Err(format!(
                "{e} - hint: a role that cannot list buckets can name them in S3_BUCKETS"
            )),
        },
        Err(e) => Err(e),
    }
}

/// The table list for `a`'s profile and whether it came from the
/// profile (`DYNAMODB_TABLES`, or `AWS_DYNAMODB_TABLES` after an
/// `AccessDenied`).
pub async fn list_tables(b: &Backends, a: &Access) -> CloudResult<(TablesPage, bool)> {
    let page = |names| TablesPage { names, next: None };
    if let Some(names) = configured_tables(&a.env) {
        return Ok((page(names), true));
    }
    let mut all = TablesPage::default();
    let mut start: Option<String> = None;
    for _ in 0..TABLE_PAGES {
        match b.ddb.list_tables(a, start.as_deref()).await {
            Ok(p) => {
                all.names.extend(p.names);
                start = p.next;
                if start.is_none() {
                    break;
                }
            }
            Err(e) if is_access_denied(&e) => {
                let legacy = a
                    .env
                    .get("AWS_DYNAMODB_TABLES")
                    .map(split_names)
                    .filter(|t| !t.is_empty());
                return match legacy {
                    Some(names) => Ok((page(names), true)),
                    None => Err(format!(
                        "{e} - hint: a role that cannot list tables can name them in DYNAMODB_TABLES"
                    )),
                };
            }
            Err(e) => return Err(e),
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

    /// `S3_BUCKETS` / `DYNAMODB_TABLES` are the lists: the account-wide
    /// listing is never called.
    #[test]
    fn configured_lists_never_call_the_listing() {
        let s3 = Arc::new(MockS3::sample());
        let ddb = Arc::new(MockDynamo::sample());
        let b = Backends {
            kv: Arc::new(MockKv::sample()),
            s3: s3.clone(),
            ddb: ddb.clone(),
            lists: Default::default(),
            vault: Default::default(),
            ec: Arc::new(crate::mock::MockElastiCache::default()),
            aws: Default::default(),
            lambda: Arc::new(crate::mock::MockLambda::default()),
        };
        let a = Access {
            env: env_with(&[
                ("S3_BUCKETS", "s3://scoped-a/,scoped-b"),
                ("DYNAMODB_TABLES", "t1\nt2"),
            ]),
            creds: None,
        };
        let (buckets, configured) = rt().block_on(list_buckets(&b, &a)).unwrap();
        assert!(configured);
        let names: Vec<&str> = buckets.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["scoped-a", "scoped-b"]);
        let (tables, configured) = rt().block_on(list_tables(&b, &a)).unwrap();
        assert!(configured);
        assert_eq!(tables.names, ["t1", "t2"]);
        assert!(!calls(&s3.calls).contains(&"ListBuckets".to_string()));
        assert!(!calls(&ddb.calls).contains(&"ListTables".to_string()));

        // Without them: the listing, not configured.
        let a = Access {
            env: env_with(&[]),
            creds: None,
        };
        let (buckets, configured) = rt().block_on(list_buckets(&b, &a)).unwrap();
        assert!(!configured && buckets.len() == 2);
        let (tables, configured) = rt().block_on(list_tables(&b, &a)).unwrap();
        assert!(!configured && tables.names.len() == 2);
    }

    /// `AccessDenied` falls back to the prefixes / the legacy table list;
    /// any other failure is the error, never replaced.
    #[test]
    fn access_denied_falls_back_and_other_errors_surface() {
        let denied = |msg: &str| {
            let d = Arc::new(Down::new(msg));
            (
                Backends {
                    kv: Arc::new(MockKv::sample()),
                    s3: d.clone(),
                    ddb: d.clone(),
                    lists: Default::default(),
                    vault: Default::default(),
                    ec: Arc::new(crate::mock::MockElastiCache::default()),
                    aws: Default::default(),
                    lambda: Arc::new(crate::mock::MockLambda::default()),
                },
                d,
            )
        };
        let (b, d) = denied("s3 403 GET /: AccessDenied: Access Denied (request id R1)");
        let a = Access {
            env: env_with(&[
                ("AWS_S3_BUCKET_PREFIXES", "app"),
                ("AWS_SAML_ACCOUNT", "123"),
                ("AWS_DYNAMODB_TABLES", "legacy-1,legacy-2"),
            ]),
            creds: None,
        };
        let (buckets, configured) = rt().block_on(list_buckets(&b, &a)).unwrap();
        assert!(configured);
        assert_eq!(buckets[0].name, "app-123-us-east-1");
        let (tables, configured) = rt().block_on(list_tables(&b, &a)).unwrap();
        assert!(configured);
        assert_eq!(tables.names, ["legacy-1", "legacy-2"]);
        assert_eq!(calls(&d.calls).len(), 2, "one listing each was tried");

        // AccessDenied without a fallback: the error plus the hint.
        let none = Access {
            env: env_with(&[]),
            creds: None,
        };
        let e = rt().block_on(list_buckets(&b, &none)).unwrap_err();
        assert!(
            e.contains("AccessDenied") && e.contains("S3_BUCKETS"),
            "{e}"
        );
        let e = rt().block_on(list_tables(&b, &none)).unwrap_err();
        assert!(e.contains("DYNAMODB_TABLES"), "{e}");

        // Another failure: shown as is, the fallbacks unused.
        let (b, _) = denied("s3 500 GET /: InternalError: boom");
        let e = rt().block_on(list_buckets(&b, &a)).unwrap_err();
        assert_eq!(e, "s3 500 GET /: InternalError: boom");
        let e = rt().block_on(list_tables(&b, &a)).unwrap_err();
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
