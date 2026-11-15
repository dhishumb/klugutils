//! The mock Lambda + CloudWatch Logs ([`MockLambda`]): functions as
//! `FunctionConfiguration` JSON, tags, versions, aliases, policies and
//! log events per function; paged like the API (or by `page` /
//! `log_page`), `deny` refuses calls with `AccessDeniedException`, every
//! call logged. Not `cfg(test)`: kludge-core's glyph guard uses it.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use crate::auth::{BoxFut, CloudEnv};
use crate::aws::{Access, CloudResult};
use crate::lambda::{
    FunctionInfo, FunctionSummary, FunctionsPage, LambdaApi, LogEvent, LogPage, PAGE_SIZE, Paged,
    short_name,
};

/// The sample's secret environment value: never on a masked screen.
pub const LAMBDA_SECRET: &str = "lambda-secret-do-not-show";

/// The sample function with everything (env, tags, versions, aliases,
/// a policy, 300 log lines in the last four minutes).
pub const LAMBDA_FN: &str = "orders-api";

/// A container-image function: no policy, no log group.
pub const LAMBDA_IMAGE_FN: &str = "thumbnailer";

/// A function whose 50 log lines are two hours old (the tail widens).
pub const LAMBDA_QUIET_FN: &str = "nightly-report";

/// The mock.
#[derive(Default)]
pub struct MockLambda {
    /// `FunctionConfiguration` objects, in list order.
    pub functions: Vec<Value>,
    pub tags: BTreeMap<String, Map<String, Value>>,
    pub versions: BTreeMap<String, Vec<Value>>,
    pub aliases: BTreeMap<String, Vec<Value>>,
    /// The policy documents (absent: no policy).
    pub policies: BTreeMap<String, Value>,
    /// Log events by function name (absent: no log group).
    pub logs: BTreeMap<String, Vec<LogEvent>>,
    /// Items per list page (`0`: [`PAGE_SIZE`]).
    pub page: usize,
    /// Events per log page (`0`: the request's limit).
    pub log_page: usize,
    /// Operations refused (`ListFunctions`, `GetPolicy`,
    /// `FilterLogEvents`, ...).
    pub deny: Vec<&'static str>,
    /// Every call fails with this.
    pub down: Mutex<Option<String>>,
    pub calls: Mutex<Vec<String>>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// A `FunctionConfiguration` for the fixtures.
pub fn lambda_config(name: &str, runtime: Option<&str>, memory: u64, timeout: u64) -> Value {
    let mut c = json!({
        "FunctionName": name,
        "FunctionArn": format!("arn:aws:lambda:us-east-1:111111111111:function:{name}"),
        "MemorySize": memory,
        "Timeout": timeout,
        "LastModified": "2026-09-30T12:34:56.000+0000",
        "Role": "arn:aws:iam::111111111111:role/lambda-exec",
        "Handler": "app.handler",
        "CodeSize": 2048,
        "Version": "$LATEST",
        "Architectures": ["arm64"],
        "PackageType": if runtime.is_some() { "Zip" } else { "Image" },
    });
    if let Some(r) = runtime {
        c["Runtime"] = json!(r);
    }
    c
}

impl MockLambda {
    /// Three functions: [`LAMBDA_FN`] (python, env with [`LAMBDA_SECRET`],
    /// tags, versions 1 and 2, alias `live`, a policy, 300 recent log
    /// lines), [`LAMBDA_IMAGE_FN`] (an image; no policy, no log group),
    /// [`LAMBDA_QUIET_FN`] (node; 50 log lines two hours old).
    pub fn sample() -> Self {
        let mut api = lambda_config(LAMBDA_FN, Some("python3.12"), 256, 30);
        api["Environment"] = json!({"Variables": {
            "DB_HOST": "db.internal.example",
            "DB_PASSWORD": LAMBDA_SECRET,
            "LOG_LEVEL": "info",
        }});
        let image = lambda_config(LAMBDA_IMAGE_FN, None, 1024, 900);
        let mut quiet = lambda_config(LAMBDA_QUIET_FN, Some("nodejs20.x"), 128, 3);
        quiet["Environment"] = json!({"Variables": {"REPORT_BUCKET": "reports"}});
        let mut versions = Vec::new();
        for v in ["$LATEST", "1", "2"] {
            let mut c = api.clone();
            c["Version"] = json!(v);
            versions.push(c);
        }
        let now = now_ms();
        let recent: Vec<LogEvent> = (0..300)
            .map(|i| LogEvent {
                timestamp: now - 240_000 + i * 800,
                stream: "2026/10/09/[$LATEST]abc".into(),
                message: format!("INFO request {i:03} handled\n"),
            })
            .collect();
        let old: Vec<LogEvent> = (0..50)
            .map(|i| LogEvent {
                timestamp: now - 2 * 3_600_000 + i * 1000,
                stream: "2026/10/09/[$LATEST]def".into(),
                message: format!("report line {i:02}"),
            })
            .collect();
        Self {
            functions: vec![api, image, quiet],
            tags: BTreeMap::from([(
                LAMBDA_FN.to_string(),
                json!({"team": "orders", "env": "dev"})
                    .as_object()
                    .cloned()
                    .unwrap_or_default(),
            )]),
            versions: BTreeMap::from([(LAMBDA_FN.to_string(), versions)]),
            aliases: BTreeMap::from([(
                LAMBDA_FN.to_string(),
                vec![json!({
                    "Name": "live",
                    "FunctionVersion": "2",
                    "AliasArn": format!("arn:aws:lambda:us-east-1:111111111111:function:{LAMBDA_FN}:live"),
                    "Description": "production traffic",
                })],
            )]),
            policies: BTreeMap::from([(
                LAMBDA_FN.to_string(),
                json!({
                    "Version": "2012-10-17",
                    "Statement": [{
                        "Sid": "apigw",
                        "Effect": "Allow",
                        "Principal": {"Service": "apigateway.amazonaws.com"},
                        "Action": "lambda:InvokeFunction",
                        "Resource": format!("arn:aws:lambda:us-east-1:111111111111:function:{LAMBDA_FN}"),
                    }],
                }),
            )]),
            logs: BTreeMap::from([
                (LAMBDA_FN.to_string(), recent),
                (LAMBDA_QUIET_FN.to_string(), old),
            ]),
            ..Self::default()
        }
    }

    /// `n` plain functions `fn-0000` .. (the windowing probe).
    pub fn many(n: usize) -> Self {
        let runtimes = ["python3.12", "nodejs20.x", "java21", "provided.al2023"];
        Self {
            functions: (0..n)
                .map(|i| {
                    lambda_config(
                        &format!("fn-{i:04}"),
                        Some(runtimes[i % runtimes.len()]),
                        128 << (i % 4),
                        3 + (i % 10) as u64,
                    )
                })
                .collect(),
            ..Self::default()
        }
    }

    /// Every call logged so far.
    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Every call fails with `e` (`None`: back up).
    pub fn set_down(&self, e: Option<&str>) {
        *self.down.lock().unwrap_or_else(|e| e.into_inner()) = e.map(str::to_string);
    }

    fn log(&self, line: String) {
        self.calls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(line);
    }

    /// The failure of `op`, when it fails.
    fn refused(&self, service: &str, op: &'static str) -> CloudResult<()> {
        if let Some(e) = self.down.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            return Err(e);
        }
        if self.deny.contains(&op) {
            let status = if service == "logs" { 400 } else { 403 };
            return Err(format!(
                "{service} {status} {op}: AccessDeniedException: User: arn:aws:sts::111111111111:assumed-role/reader/me is not authorized to perform: {service}:{op} (request id mock-1)"
            ));
        }
        Ok(())
    }

    fn find(&self, function: &str) -> Option<&Value> {
        let n = short_name(function);
        self.functions
            .iter()
            .find(|c| c["FunctionName"].as_str() == Some(n))
    }

    fn not_found(op: &str, function: &str) -> String {
        format!(
            "lambda 404 {op}: ResourceNotFoundException: Function not found: {function} (request id mock-1)"
        )
    }

    fn page_of(&self, items: &[Value], marker: Option<&str>) -> Paged {
        let size = if self.page == 0 {
            PAGE_SIZE as usize
        } else {
            self.page
        };
        let at: usize = marker.and_then(|m| m.parse().ok()).unwrap_or(0);
        let end = (at + size).min(items.len());
        Paged {
            items: items.get(at..end).unwrap_or(&[]).to_vec(),
            next: (end < items.len()).then(|| end.to_string()),
        }
    }
}

fn ready<'a, T: Send + 'a>(v: T) -> BoxFut<'a, T> {
    Box::pin(async move { v })
}

impl LambdaApi for MockLambda {
    fn list_functions<'a>(
        &'a self,
        _a: &'a Access,
        marker: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<FunctionsPage>> {
        self.log(format!("ListFunctions {}", marker.unwrap_or("-")));
        let r = self.refused("lambda", "ListFunctions").map(|_| {
            let p = self.page_of(&self.functions, marker);
            FunctionsPage {
                functions: p.items.iter().map(FunctionSummary::from_config).collect(),
                next: p.next,
            }
        });
        ready(r)
    }

    fn get_function<'a>(
        &'a self,
        _a: &'a Access,
        function: &'a str,
    ) -> BoxFut<'a, CloudResult<FunctionInfo>> {
        self.log(format!("GetFunction {function}"));
        let r = self.refused("lambda", "GetFunction").and_then(|_| {
            let c = self
                .find(function)
                .ok_or_else(|| Self::not_found("GetFunction", function))?;
            let name = short_name(function);
            let code = if c["PackageType"] == "Image" {
                json!({"RepositoryType": "ECR", "ImageUri": format!("111111111111.dkr.ecr.us-east-1.amazonaws.com/{name}:latest")})
            } else {
                json!({
                    "RepositoryType": "S3",
                    "Location": format!("https://awslambda-us-east-1-tasks.s3.us-east-1.amazonaws.com/snapshots/111111111111/{name}?X-Amz-Security-Token=presigned-token-do-not-show&X-Amz-Signature=abc"),
                })
            };
            Ok(FunctionInfo {
                config: c.clone(),
                code,
                tags: self.tags.get(name).cloned().unwrap_or_default(),
                concurrency: None,
            })
        });
        ready(r)
    }

    fn list_versions<'a>(
        &'a self,
        _a: &'a Access,
        function: &'a str,
        marker: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<Paged>> {
        self.log(format!(
            "ListVersionsByFunction {function} {}",
            marker.unwrap_or("-")
        ));
        let r = self
            .refused("lambda", "ListVersionsByFunction")
            .and_then(|_| {
                let c = self
                    .find(function)
                    .ok_or_else(|| Self::not_found("ListVersionsByFunction", function))?;
                let all = self
                    .versions
                    .get(short_name(function))
                    .cloned()
                    .unwrap_or_else(|| vec![c.clone()]);
                Ok(self.page_of(&all, marker))
            });
        ready(r)
    }

    fn list_aliases<'a>(
        &'a self,
        _a: &'a Access,
        function: &'a str,
        marker: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<Paged>> {
        self.log(format!("ListAliases {function} {}", marker.unwrap_or("-")));
        let r = self.refused("lambda", "ListAliases").and_then(|_| {
            self.find(function)
                .ok_or_else(|| Self::not_found("ListAliases", function))?;
            let all = self
                .aliases
                .get(short_name(function))
                .cloned()
                .unwrap_or_default();
            Ok(self.page_of(&all, marker))
        });
        ready(r)
    }

    fn get_policy<'a>(
        &'a self,
        _a: &'a Access,
        function: &'a str,
    ) -> BoxFut<'a, CloudResult<Option<Value>>> {
        self.log(format!("GetPolicy {function}"));
        let r = self.refused("lambda", "GetPolicy").map(|_| {
            self.policies
                .get(short_name(function))
                .map(|p| json!({"Policy": p, "RevisionId": "rev-1"}))
        });
        ready(r)
    }

    fn filter_log_events<'a>(
        &'a self,
        _a: &'a Access,
        group: &'a str,
        start: i64,
        token: Option<&'a str>,
        limit: u32,
    ) -> BoxFut<'a, CloudResult<LogPage>> {
        self.log(format!("FilterLogEvents {group} {}", token.unwrap_or("-")));
        let r = self.refused("logs", "FilterLogEvents").and_then(|_| {
            let name = group.strip_prefix("/aws/lambda/").unwrap_or(group);
            let all = self.logs.get(name).ok_or_else(|| {
                "logs 400 FilterLogEvents: ResourceNotFoundException: The specified log group does not exist. (request id mock-1)".to_string()
            })?;
            let inside: Vec<&LogEvent> = all.iter().filter(|e| e.timestamp >= start).collect();
            let size = if self.log_page == 0 {
                limit as usize
            } else {
                self.log_page
            };
            let at: usize = token.and_then(|t| t.parse().ok()).unwrap_or(0);
            let end = (at + size.max(1)).min(inside.len());
            Ok(LogPage {
                events: inside
                    .get(at..end)
                    .unwrap_or(&[])
                    .iter()
                    .map(|e| (*e).clone())
                    .collect(),
                next: (end < inside.len()).then(|| end.to_string()),
            })
        });
        ready(r)
    }
}

/// A profile for the Lambda view over the mocks: static keys and a
/// region (and `extra`).
pub fn lambda_env(profile: &str, extra: &[(&str, &str)]) -> CloudEnv {
    let mut v = vec![
        ("AWS_REGION".to_string(), "us-east-1".to_string()),
        ("AWS_ACCESS_KEY_ID".to_string(), "AKIAMOCK".to_string()),
        (
            "AWS_SECRET_ACCESS_KEY".to_string(),
            "mock-secret-do-not-show".to_string(),
        ),
    ];
    v.extend(extra.iter().map(|(k, x)| (k.to_string(), x.to_string())));
    CloudEnv::new(profile, v, vec![])
}
