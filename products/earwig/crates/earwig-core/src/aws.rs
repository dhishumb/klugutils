//! AWS calls: what an HTTP flow to AWS was, read from the wire.
//!
//! For each flow that talks to AWS ([`analyze`]): the service, the
//! operation, the region, the resources it names (table, bucket and key,
//! function, model, queue, ...), the request id, the error code and
//! message of a failure, whether it was throttled, the SDK's retry attempt,
//! and per service what helps most (DynamoDB: keys, key condition,
//! consumed capacity, item counts; Bedrock: model, tokens, stop reason).
//!
//! The protocols are told apart from the request itself, so local
//! emulators (DynamoDB Local, LocalStack) are recognised by their SigV4
//! signature as well as real endpoints by their hostname:
//!
//! - JSON 1.0/1.1 (`X-Amz-Target: DynamoDB_20120810.GetItem`): DynamoDB,
//!   SQS, KMS, Secrets Manager, SSM, CloudWatch Logs, Kinesis, ...;
//! - REST-JSON (the operation is the method and path): Bedrock, Lambda,
//!   API Gateway;
//! - REST-XML: S3;
//! - Query (`Action=...` in a form body or the query string): STS, SNS,
//!   SQS (older SDKs), IAM, EC2, CloudFormation;
//! - event streams (`application/vnd.amazon.eventstream`) are decoded by
//!   [`crate::body`] before they get here.
//!
//! Everything is read from the bounded, already-redacted previews: a
//! value earwig redacted is never used. A TLS flow earwig could not
//! decrypt gives only what its server name says (service, region) and
//! [`AwsCall::encrypted`].

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::{Flow, FlowKind, HttpMessage, ServiceCategory};
use crate::table::{SortKey, Tabular, clock, human_bytes, human_duration};

/// How an AWS API encodes its requests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AwsProtocol {
    /// `X-Amz-Target` and a JSON body (DynamoDB, SQS, KMS, ...).
    Json,
    /// Method and path name the operation, JSON bodies (Bedrock, Lambda).
    RestJson,
    /// Method and path name the operation, XML bodies (S3).
    RestXml,
    /// `Action=` form parameters, XML answers (STS, SNS, IAM, EC2).
    Query,
    /// Not known (encrypted, or not recognised).
    #[default]
    #[serde(other)]
    Unknown,
}

impl AwsProtocol {
    pub fn as_str(self) -> &'static str {
        match self {
            AwsProtocol::Json => "json",
            AwsProtocol::RestJson => "rest-json",
            AwsProtocol::RestXml => "rest-xml",
            AwsProtocol::Query => "query",
            AwsProtocol::Unknown => "",
        }
    }
}

/// One AWS API call, as far as the wire shows it ([`Flow::aws`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct AwsCall {
    /// The service, as people say it: `DynamoDB`, `Bedrock Runtime`, `S3`.
    pub service: String,
    /// The name requests are signed for (`dynamodb`, `bedrock`, `s3`),
    /// from the SigV4 credential scope or the endpoint.
    #[serde(default)]
    pub signing_name: Option<String>,
    /// `GetItem`, `Converse`, `GetCallerIdentity`, ...
    #[serde(default)]
    pub operation: Option<String>,
    /// The region from the hostname, else from the signature's scope.
    #[serde(default)]
    pub region: Option<String>,
    #[serde(default)]
    pub protocol: AwsProtocol,
    /// The main resource the call names: a table, `bucket/key`, a
    /// function, a model id, a queue URL, an ARN.
    #[serde(default)]
    pub resource: Option<String>,
    /// Every resource-like parameter seen, labelled (`table`, `index`,
    /// `key`, `bucket`, `model`, ...).
    #[serde(default)]
    pub resources: Vec<(String, String)>,
    /// AWS's request id (`x-amzn-RequestId`, `x-amz-request-id`,
    /// `<RequestId>`), to quote to AWS support or find in CloudTrail.
    #[serde(default)]
    pub request_id: Option<String>,
    /// The error code of a failure (`ValidationException`,
    /// `ConditionalCheckFailedException`, `NoSuchKey`, Lambda's
    /// `FunctionError: Unhandled`).
    #[serde(default)]
    pub error_code: Option<String>,
    #[serde(default)]
    pub error_message: Option<String>,
    /// The call was throttled (429, or a throttling error code).
    #[serde(default)]
    pub throttled: bool,
    /// The SDK's attempt number (`amz-sdk-request: attempt=2; max=3`):
    /// above 1, this call is a retry.
    #[serde(default)]
    pub attempt: Option<u32>,
    #[serde(default)]
    pub max_attempts: Option<u32>,
    /// The SDK from the User-Agent (`Boto3/1.35.0`, `aws-cli/2.17.0`,
    /// `aws-sdk-js/3.600.0`).
    #[serde(default)]
    pub sdk: Option<String>,
    /// Model tokens (Bedrock), when the answer reports them.
    #[serde(default)]
    pub input_tokens: Option<u64>,
    #[serde(default)]
    pub output_tokens: Option<u64>,
    /// DynamoDB capacity units the call consumed (summed over tables), as
    /// the decimal AWS sent; present when the request asked for it.
    #[serde(default)]
    pub consumed_capacity: Option<String>,
    /// Items returned (DynamoDB `Count`, 1 or 0 for `GetItem`).
    #[serde(default)]
    pub item_count: Option<u64>,
    /// Further readings, labelled: `key condition`, `scanned`, `stop
    /// reason`, `max tokens`, `latency (AWS)`, `invocation type`, ...
    #[serde(default)]
    pub details: Vec<(String, String)>,
    /// The contents were not seen (TLS not decrypted): only the service
    /// and region from the server name are known.
    #[serde(default)]
    pub encrypted: bool,
}

impl AwsCall {
    /// `DynamoDB GetItem` or `S3` when the operation is unknown.
    pub fn title(&self) -> String {
        match &self.operation {
            Some(op) => format!("{} {op}", self.service),
            None => self.service.clone(),
        }
    }

    /// Did the call fail (an error code, or the flow's status said so)?
    pub fn failed(&self) -> bool {
        self.error_code.is_some()
    }

    fn detail(&mut self, k: &str, v: impl Into<String>) {
        let v = v.into();
        if !v.is_empty() && !self.details.iter().any(|(dk, _)| dk == k) {
            self.details.push((k.to_string(), v));
        }
    }

    fn resource(&mut self, label: &str, value: impl Into<String>) {
        let value = value.into();
        if value.is_empty() || value.starts_with("[redacted") {
            return;
        }
        if self.resource.is_none() {
            self.resource = Some(value.clone());
        }
        if !self
            .resources
            .iter()
            .any(|(k, v)| k == label && *v == value)
        {
            self.resources.push((label.to_string(), value));
        }
    }
}

/// Error codes that mean "slow down".
const THROTTLING: &[&str] = &[
    "Throttling",
    "ThrottlingException",
    "ThrottledException",
    "RequestThrottled",
    "RequestThrottledException",
    "TooManyRequestsException",
    "ProvisionedThroughputExceededException",
    "RequestLimitExceeded",
    "SlowDown",
    "BandwidthLimitExceeded",
    "LimitExceededException",
    "EC2ThrottledException",
    "PriorRequestNotComplete",
    "TransactionInProgressException",
    "serviceUnavailableException",
    "throttlingException",
];

fn is_aws_host(host: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    h.ends_with(".amazonaws.com") || h.ends_with(".amazonaws.com.cn") || h.ends_with(".api.aws")
}

/// `(region, service)` from a SigV4 `Authorization` value's credential
/// scope (`Credential=<key>/<date>/<region>/<service>/aws4_request`; the
/// key itself is redacted and not needed).
fn sigv4_scope(auth: &str) -> Option<(String, String)> {
    if !auth.starts_with("AWS4-") {
        return None;
    }
    let at = auth.find("Credential=")? + "Credential=".len();
    // Up to `/aws4_request`: the redacted key id before the scope has a
    // space and a comma in it (`[redacted, 20 chars]`).
    let end = auth[at..].find("/aws4_request")? + at;
    let parts: Vec<&str> = auth[at..end].rsplitn(4, '/').collect();
    // [service, region, date, key]
    match parts.as_slice() {
        [service, region, _date, _key] if !service.is_empty() && !region.is_empty() => {
            Some((region.to_string(), service.to_string()))
        }
        _ => None,
    }
}

/// The service an `X-Amz-Target` prefix belongs to (signing name).
fn target_service(prefix: &str) -> Option<&'static str> {
    let p = prefix.to_ascii_lowercase();
    Some(match () {
        _ if p.starts_with("dynamodbstreams") => "dynamodb",
        _ if p.starts_with("dynamodb") => "dynamodb",
        _ if p.starts_with("kinesis") => "kinesis",
        _ if p.starts_with("firehose") => "firehose",
        _ if p == "amazonsqs" => "sqs",
        _ if p == "trentservice" => "kms",
        _ if p == "secretsmanager" => "secretsmanager",
        _ if p == "amazonssm" => "ssm",
        _ if p.starts_with("logs") => "logs",
        _ if p == "awsevents" => "events",
        _ if p == "awsstepfunctions" => "states",
        _ if p.starts_with("awscognitoidentityproviderservice") => "cognito-idp",
        _ if p.starts_with("awscognitoidentityservice") => "cognito-identity",
        _ if p.starts_with("amazonec2containerregistry") => "ecr",
        _ if p.starts_with("amazonec2containerservice") => "ecs",
        _ if p.starts_with("graniteserviceversion") => "monitoring",
        _ if p.starts_with("awsieservicecommercev") => "cloudtrail",
        _ if p.starts_with("com.amazonaws.cloudtrail") => "cloudtrail",
        _ if p.starts_with("awsorganizationsv") => "organizations",
        _ if p.starts_with("athena") => "athena",
        _ if p.starts_with("awsglue") => "glue",
        _ if p.starts_with("certificatemanager") => "acm",
        _ if p.starts_with("redshiftdata") => "redshift-data",
        _ => return None,
    })
}

/// The endpoint prefix as services are keyed here: `s3-us-west-2` and
/// `s3-fips` are `s3`.
fn endpoint_name(label: &str) -> String {
    let l = label.strip_suffix("-fips").unwrap_or(label);
    if l == "s3" || (l.starts_with("s3-") && !matches!(l, "s3-control" | "s3-accesspoint")) {
        "s3".into()
    } else {
        l.to_string()
    }
}

/// Display name for a signing name or endpoint prefix.
fn display_name(id: &str) -> String {
    match crate::services::aws_label_name(id) {
        Some(n) => n.to_string(),
        None => id.to_string(),
    }
}

/// Percent-decode a path segment or form value (`+` as space for forms).
fn pct_decode(s: &str, plus_space: bool) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok();
                match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(v) => {
                        out.push(v);
                        i += 3;
                        continue;
                    }
                    None => out.push(b'%'),
                }
            }
            b'+' if plus_space => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `a=1&b=x%2Fy` as pairs (decoded).
fn form_pairs(s: &str) -> Vec<(String, String)> {
    s.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| match p.split_once('=') {
            Some((k, v)) => (pct_decode(k, true), pct_decode(v, true)),
            None => (pct_decode(p, true), String::new()),
        })
        .collect()
}

fn header<'a>(m: Option<&'a HttpMessage>, name: &str) -> Option<&'a str> {
    m.and_then(|m| m.header(name))
}

/// The preview as JSON, when it parses (it may be cut).
fn body_json(m: Option<&HttpMessage>) -> Option<Value> {
    let p = m?.body_preview.as_deref()?.trim();
    if !p.starts_with('{') {
        return None;
    }
    serde_json::from_str(p).ok()
}

/// `"key": "value"` found anywhere in a (possibly cut) JSON text.
fn json_string_in(text: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let mut from = 0;
    while let Some(i) = text[from..].find(&pat) {
        let rest = text[from + i + pat.len()..].trim_start();
        if let Some(rest) = rest.strip_prefix(':') {
            let rest = rest.trim_start();
            if let Some(v) = rest.strip_prefix('"') {
                let mut out = String::new();
                let mut chars = v.chars();
                while let Some(c) = chars.next() {
                    match c {
                        '\\' => {
                            if let Some(n) = chars.next() {
                                out.push(n);
                            }
                        }
                        '"' => return Some(out),
                        c => out.push(c),
                    }
                }
                return None;
            }
        }
        from += i + pat.len();
    }
    None
}

/// `<Name>value</Name>` in a (possibly cut) XML text.
fn xml_text(text: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let a = text.find(&open)? + open.len();
    let b = text[a..].find(&close)? + a;
    Some(text[a..b].trim().to_string())
}

fn str_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// A DynamoDB attribute value, compactly: `{"S":"a"}` → `a`.
fn ddb_value(v: &Value) -> String {
    match v {
        Value::Object(m) if m.len() == 1 => {
            let (t, x) = m.iter().next().expect("one entry");
            match (t.as_str(), x) {
                ("S" | "N" | "B", Value::String(s)) => s.clone(),
                ("BOOL", Value::Bool(b)) => b.to_string(),
                ("NULL", _) => "null".into(),
                _ => x.to_string(),
            }
        }
        other => other.to_string(),
    }
}

/// `pk=user#1, sk=2024` from a DynamoDB key map.
fn ddb_key(v: &Value) -> Option<String> {
    let m = v.as_object()?;
    let mut parts: Vec<String> = m
        .iter()
        .map(|(k, x)| format!("{k}={}", ddb_value(x)))
        .collect();
    parts.sort();
    (!parts.is_empty()).then(|| parts.join(", "))
}

/// Sum of `CapacityUnits` in a `ConsumedCapacity` object or list.
fn capacity(v: &Value) -> Option<f64> {
    match v {
        Value::Array(a) => {
            let xs: Vec<f64> = a.iter().filter_map(capacity).collect();
            (!xs.is_empty()).then(|| xs.iter().sum())
        }
        Value::Object(o) => o.get("CapacityUnits").and_then(Value::as_f64),
        _ => None,
    }
}

fn fmt_units(x: f64) -> String {
    let s = format!("{x:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// What the request names, for JSON-protocol services.
fn json_resources(call: &mut AwsCall, body: &Value) {
    const KEYS: &[(&str, &str)] = &[
        ("TableName", "table"),
        ("IndexName", "index"),
        ("QueueUrl", "queue"),
        ("TopicArn", "topic"),
        ("StreamName", "stream"),
        ("StreamARN", "stream"),
        ("DeliveryStreamName", "stream"),
        ("FunctionName", "function"),
        ("SecretId", "secret"),
        ("KeyId", "key"),
        ("Name", "name"),
        ("logGroupName", "log group"),
        ("logStreamName", "log stream"),
        ("stateMachineArn", "state machine"),
        ("executionArn", "execution"),
        ("RoleArn", "role"),
        ("ResourceArn", "resource"),
        ("repositoryName", "repository"),
        ("cluster", "cluster"),
        ("UserPoolId", "user pool"),
        ("EventBusName", "event bus"),
    ];
    for (k, label) in KEYS {
        if let Some(v) = body.get(k).and_then(str_of) {
            call.resource(label, v);
        }
    }
}

fn dynamodb(call: &mut AwsCall, req: Option<&Value>, resp: Option<&Value>, resp_text: &str) {
    if let Some(b) = req {
        if let Some(items) = b.get("RequestItems").and_then(Value::as_object) {
            for (table, v) in items {
                let n = v
                    .as_array()
                    .map(Vec::len)
                    .or_else(|| v.get("Keys").and_then(Value::as_array).map(Vec::len));
                call.resource("table", table.clone());
                if let Some(n) = n {
                    call.detail(&format!("{table} items"), n.to_string());
                }
            }
        }
        if let Some(items) = b.get("TransactItems").and_then(Value::as_array) {
            call.detail("transact items", items.len().to_string());
            for it in items {
                if let Some(o) = it.as_object() {
                    for (_, x) in o {
                        if let Some(t) = x.get("TableName").and_then(str_of) {
                            call.resource("table", t);
                        }
                    }
                }
            }
        }
        if let Some(k) = b.get("Key").and_then(ddb_key) {
            call.resource("key", k);
        }
        let values = b.get("ExpressionAttributeValues");
        let names = b.get("ExpressionAttributeNames");
        for (field, label) in [
            ("KeyConditionExpression", "key condition"),
            ("FilterExpression", "filter"),
            ("ConditionExpression", "condition"),
            ("UpdateExpression", "update"),
            ("ProjectionExpression", "projection"),
        ] {
            if let Some(e) = b.get(field).and_then(Value::as_str) {
                call.detail(label, substitute(e, names, values));
            }
        }
        if let Some(l) = b.get("Limit").and_then(str_of) {
            call.detail("limit", l);
        }
        if b.get("ScanIndexForward") == Some(&Value::Bool(false)) {
            call.detail("order", "descending");
        }
        if b.get("ConsistentRead") == Some(&Value::Bool(true)) {
            call.detail("consistent read", "yes");
        }
        if let Some(s) = b.get("Segment").and_then(str_of) {
            let total = b.get("TotalSegments").and_then(str_of).unwrap_or_default();
            call.detail("segment", format!("{s}/{total}"));
        }
        if b.get("ExclusiveStartKey").is_some() {
            call.detail("page", "continued (ExclusiveStartKey)");
        }
    }
    if let Some(r) = resp {
        if let Some(c) = r.get("ConsumedCapacity").and_then(capacity) {
            call.consumed_capacity = Some(fmt_units(c));
        }
        if let Some(n) = r.get("Count").and_then(Value::as_u64) {
            call.item_count = Some(n);
        } else if call.operation.as_deref() == Some("GetItem") {
            call.item_count = Some(u64::from(r.get("Item").is_some()));
        }
        if let Some(n) = r.get("ScannedCount").and_then(Value::as_u64) {
            call.detail("scanned", n.to_string());
        }
        if r.get("LastEvaluatedKey").is_some() {
            call.detail("more pages", "yes (LastEvaluatedKey)");
        }
        for k in ["UnprocessedItems", "UnprocessedKeys"] {
            if let Some(m) = r.get(k).and_then(Value::as_object)
                && !m.is_empty()
            {
                call.detail("unprocessed", format!("{} table(s)", m.len()));
            }
        }
    } else if let Some(c) = json_number_in(resp_text, "CapacityUnits") {
        // A cut answer: the first table's units at least.
        call.consumed_capacity = Some(c);
    }
}

/// A number after `"key":` anywhere in a (possibly cut) JSON text.
fn json_number_in(text: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let i = text.find(&pat)? + pat.len();
    let rest = text[i..].trim_start().strip_prefix(':')?.trim_start();
    let n: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
        .collect();
    (!n.is_empty()).then_some(n)
}

/// A DynamoDB expression with `#name` and `:value` placeholders filled
/// in: `pk = :pk` → `pk = user#1`.
fn substitute(expr: &str, names: Option<&Value>, values: Option<&Value>) -> String {
    let mut out = String::new();
    let b = expr.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i] as char;
        if c == '#' || c == ':' {
            let j = expr[i + 1..]
                .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
                .map_or(expr.len(), |k| i + 1 + k);
            let token = &expr[i..j];
            let found = if c == '#' {
                names.and_then(|n| n.get(token)).and_then(str_of)
            } else {
                values.and_then(|v| v.get(token)).map(|v| {
                    let s = ddb_value(v);
                    if v.get("S").is_some() {
                        format!("\"{s}\"")
                    } else {
                        s
                    }
                })
            };
            out.push_str(found.as_deref().unwrap_or(token));
            i = j.max(i + 1);
            continue;
        }
        out.push(c);
        i += c.len_utf8();
    }
    out
}

fn bedrock(call: &mut AwsCall, req: Option<&Value>, resp: Option<&Value>, f: &Flow) {
    if let Some(b) = req {
        let max = b
            .pointer("/inferenceConfig/maxTokens")
            .or_else(|| b.get("max_tokens"))
            .or_else(|| b.pointer("/textGenerationConfig/maxTokenCount"))
            .and_then(str_of);
        if let Some(m) = max {
            call.detail("max tokens", m);
        }
        if let Some(n) = b.get("messages").and_then(Value::as_array) {
            call.detail("messages", n.len().to_string());
        }
        if let Some(n) = b.pointer("/toolConfig/tools").and_then(Value::as_array) {
            call.detail("tools", n.len().to_string());
        } else if let Some(n) = b.get("tools").and_then(Value::as_array) {
            call.detail("tools", n.len().to_string());
        }
    }
    fn read_usage(call: &mut AwsCall, v: &Value) {
        for (inp, out) in [
            ("/usage/inputTokens", "/usage/outputTokens"),
            ("/usage/input_tokens", "/usage/output_tokens"),
            (
                "/message/usage/input_tokens",
                "/message/usage/output_tokens",
            ),
            (
                "/amazon-bedrock-invocationMetrics/inputTokenCount",
                "/amazon-bedrock-invocationMetrics/outputTokenCount",
            ),
        ] {
            if let Some(n) = v.pointer(inp).and_then(Value::as_u64) {
                call.input_tokens = Some(n);
            }
            if let Some(n) = v.pointer(out).and_then(Value::as_u64) {
                call.output_tokens = Some(n);
            }
        }
        if let Some(s) = v
            .get("stopReason")
            .or_else(|| v.get("stop_reason"))
            .or_else(|| v.pointer("/delta/stop_reason"))
            .and_then(Value::as_str)
        {
            call.details.retain(|(k, _)| k != "stop reason");
            call.detail("stop reason", s);
        }
        if let Some(ms) = v
            .pointer("/metrics/latencyMs")
            .or_else(|| v.pointer("/amazon-bedrock-invocationMetrics/invocationLatency"))
            .and_then(str_of)
        {
            call.detail("latency (AWS)", format!("{ms} ms"));
        }
    }
    if let Some(r) = resp {
        read_usage(call, r);
    }
    let resp_msg = f.response.as_ref();
    // InvokeModel answers carry the counts as headers too.
    if let Some(n) =
        header(resp_msg, "x-amzn-bedrock-input-token-count").and_then(|v| v.parse().ok())
    {
        call.input_tokens = Some(n);
    }
    if let Some(n) =
        header(resp_msg, "x-amzn-bedrock-output-token-count").and_then(|v| v.parse().ok())
    {
        call.output_tokens = Some(n);
    }
    if let Some(ms) = header(resp_msg, "x-amzn-bedrock-invocation-latency") {
        call.detail("latency (AWS)", format!("{ms} ms"));
    }
    // A decoded event stream: one `event <type> <json>` line per event.
    if let Some(text) = resp_msg.and_then(|m| m.body_preview.as_deref())
        && header(resp_msg, "content-type").is_some_and(|c| c.contains("eventstream"))
    {
        let mut events = 0;
        for line in text.lines() {
            let mut parts = line.splitn(3, ' ');
            let (Some(kind), Some(_name), json) = (parts.next(), parts.next(), parts.next()) else {
                continue;
            };
            if !matches!(kind, "event" | "exception" | "error") {
                continue;
            }
            events += 1;
            if let Some(v) = json.and_then(|j| serde_json::from_str::<Value>(j).ok()) {
                read_usage(call, &v);
            }
        }
        call.detail("events", events.to_string());
    }
}

/// The operation and resources of a REST call, per service.
fn rest_operation(call: &mut AwsCall, id: &str, method: &str, path: &str, f: &Flow, host: &str) {
    let segs: Vec<String> = path
        .split('?')
        .next()
        .unwrap_or("")
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| pct_decode(s, false))
        .collect();
    let s: Vec<&str> = segs.iter().map(String::as_str).collect();
    let op = |name: &str| Some(name.to_string());
    match id {
        "bedrock-runtime" | "bedrock" if s.first() == Some(&"model") && s.len() >= 3 => {
            call.resource("model", s[1]);
            call.operation = match s[2] {
                "converse" => op("Converse"),
                "converse-stream" => op("ConverseStream"),
                "invoke" => op("InvokeModel"),
                "invoke-with-response-stream" => op("InvokeModelWithResponseStream"),
                "count-tokens" => op("CountTokens"),
                other => op(other),
            };
        }
        "bedrock-runtime" if s.first() == Some(&"guardrail") => {
            if let Some(g) = s.get(1) {
                call.resource("guardrail", *g);
            }
            call.operation = op("ApplyGuardrail");
        }
        "bedrock-runtime" if s.first() == Some(&"async-invoke") => {
            call.operation = match method {
                "POST" => op("StartAsyncInvoke"),
                _ if s.len() > 1 => op("GetAsyncInvoke"),
                _ => op("ListAsyncInvokes"),
            };
        }
        "bedrock-agent-runtime" => {
            if s.first() == Some(&"agents") {
                if let Some(a) = s.get(1) {
                    call.resource("agent", *a);
                }
                if let Some(a) = s.get(3) {
                    call.resource("alias", *a);
                }
                call.operation = op("InvokeAgent");
            } else if s.first() == Some(&"knowledgebases") {
                if let Some(k) = s.get(1) {
                    call.resource("knowledge base", *k);
                }
                call.operation = op("Retrieve");
            } else if s.first() == Some(&"retrieveAndGenerate") {
                call.operation = op("RetrieveAndGenerate");
            } else if s.first() == Some(&"flows") {
                if let Some(fl) = s.get(1) {
                    call.resource("flow", *fl);
                }
                call.operation = op("InvokeFlow");
            }
        }
        "bedrock-agentcore" if s.first() == Some(&"runtimes") => {
            if let Some(r) = s.get(1) {
                call.resource("runtime", *r);
            }
            call.operation = match s.get(2).copied() {
                Some("invocations") => op("InvokeAgentRuntime"),
                Some("stopruntimesession") => op("StopRuntimeSession"),
                Some(other) => op(other),
                None => None,
            };
        }
        "bedrock" if s.first() == Some(&"foundation-models") => {
            call.operation = if s.len() > 1 {
                call.resource("model", s[1]);
                op("GetFoundationModel")
            } else {
                op("ListFoundationModels")
            };
        }
        "bedrock" if s.first() == Some(&"inference-profiles") => {
            call.operation = if s.len() > 1 {
                call.resource("inference profile", s[1]);
                op("GetInferenceProfile")
            } else {
                op("ListInferenceProfiles")
            };
        }
        "lambda" if s.get(1) == Some(&"functions") => {
            if let Some(name) = s.get(2) {
                call.resource("function", *name);
            }
            call.operation = match (method, s.get(3).copied()) {
                ("POST", Some("invocations")) => op("Invoke"),
                ("POST", Some("response-streaming-invocations")) => op("InvokeWithResponseStream"),
                ("GET", None) if s.len() == 2 => op("ListFunctions"),
                ("GET", None) => op("GetFunction"),
                ("GET", Some("configuration")) => op("GetFunctionConfiguration"),
                ("PUT", Some("configuration")) => op("UpdateFunctionConfiguration"),
                ("PUT", Some("code")) => op("UpdateFunctionCode"),
                ("DELETE", None) => op("DeleteFunction"),
                ("POST", None) => op("CreateFunction"),
                _ => None,
            };
            let req = f.http.as_ref();
            if let Some(t) = header(req, "x-amz-invocation-type") {
                call.detail("invocation type", t);
            }
            let resp = f.response.as_ref();
            if let Some(e) = header(resp, "x-amz-function-error") {
                call.error_code = Some(format!("FunctionError: {e}"));
            }
            if let Some(v) = header(resp, "x-amz-executed-version") {
                call.detail("executed version", v);
            }
        }
        "s3" => s3_operation(call, method, path, &s, f, host),
        "execute-api" => {
            if let Some(api) = host.split('.').next() {
                call.resource("api", api);
            }
            call.operation = Some(format!("{method} {}", path.split('?').next().unwrap_or("")));
        }
        _ => {}
    }
}

fn s3_operation(call: &mut AwsCall, method: &str, path: &str, s: &[&str], f: &Flow, host: &str) {
    let h = host.to_ascii_lowercase();
    // Virtual-hosted (`bucket.s3.us-east-1.amazonaws.com`) or path style.
    let vhost_bucket = h
        .find(".s3.")
        .or_else(|| h.find(".s3-"))
        .map(|i| host[..i].to_string());
    let (bucket, key) = match vhost_bucket {
        Some(b) => (Some(b), s.join("/")),
        None => (
            s.first().map(|b| (*b).to_string()),
            s.get(1..).map(|k| k.join("/")).unwrap_or_default(),
        ),
    };
    let query = path.split_once('?').map(|(_, q)| q).unwrap_or("");
    let q: Vec<(String, String)> = form_pairs(query);
    let has = |k: &str| q.iter().any(|(n, _)| n == k);
    let copy = header(f.http.as_ref(), "x-amz-copy-source").is_some();
    let op = match (bucket.is_some(), !key.is_empty(), method) {
        (false, _, "GET") => "ListBuckets",
        (true, true, "GET") if has("uploadId") => "ListParts",
        (true, true, "GET") if has("tagging") => "GetObjectTagging",
        (true, true, "GET") => "GetObject",
        (true, true, "HEAD") => "HeadObject",
        (true, true, "PUT") if has("partNumber") => "UploadPart",
        (true, true, "PUT") if copy => "CopyObject",
        (true, true, "PUT") => "PutObject",
        (true, true, "DELETE") if has("uploadId") => "AbortMultipartUpload",
        (true, true, "DELETE") => "DeleteObject",
        (true, true, "POST") if has("uploads") => "CreateMultipartUpload",
        (true, true, "POST") if has("uploadId") => "CompleteMultipartUpload",
        (true, false, "GET") if has("list-type") => "ListObjectsV2",
        (true, false, "GET") if has("location") => "GetBucketLocation",
        (true, false, "GET") if has("versions") => "ListObjectVersions",
        (true, false, "GET") if has("uploads") => "ListMultipartUploads",
        (true, false, "GET") => "ListObjects",
        (true, false, "HEAD") => "HeadBucket",
        (true, false, "PUT") => "CreateBucket",
        (true, false, "DELETE") => "DeleteBucket",
        (true, false, "POST") if has("delete") => "DeleteObjects",
        _ => "",
    };
    if !op.is_empty() {
        call.operation = Some(op.to_string());
    }
    if let Some(b) = bucket {
        if key.is_empty() {
            call.resource("bucket", b.clone());
        } else {
            call.resource("object", format!("{b}/{key}"));
            call.resource("bucket", b);
        }
    }
    if let Some((_, p)) = q.iter().find(|(k, _)| k == "prefix") {
        call.detail("prefix", p.clone());
    }
    if let Some(resp) = f.response.as_ref()
        && let Some(text) = resp.body_preview.as_deref()
        && let Some(n) = xml_text(text, "KeyCount")
    {
        call.item_count = n.parse().ok();
    }
}

/// Read an AWS call from a flow, or `None` when the flow is not one.
pub fn analyze(f: &Flow) -> Option<AwsCall> {
    let req = f.http.as_ref();
    let host = f
        .host
        .clone()
        .or_else(|| header(req, "host").map(|h| h.split(':').next().unwrap_or(h).to_string()))
        .or_else(|| f.sni.clone())
        .unwrap_or_default();
    let auth = header(req, "authorization").unwrap_or("");
    let scope = sigv4_scope(auth);
    let target = header(req, "x-amz-target");
    let by_host = is_aws_host(&host)
        || f.service
            .as_ref()
            .is_some_and(|s| s.category == ServiceCategory::Aws);
    if !by_host && scope.is_none() && target.is_none() {
        return None;
    }
    let host_service = crate::services::aws_service(&host);
    let mut call = AwsCall::default();
    // The endpoint prefix: `bedrock-runtime` from `bedrock-runtime.us-east-1...`.
    let endpoint_id = host_service.as_ref().and_then(|_| {
        host.to_ascii_lowercase()
            .split('.')
            .rev()
            .find(|l| crate::services::aws_label_name(l).is_some())
            .map(endpoint_name)
    });
    call.signing_name = scope.as_ref().map(|(_, s)| s.clone());
    call.region = host_service
        .as_ref()
        .and_then(|s| s.region.clone())
        .or_else(|| scope.as_ref().map(|(r, _)| r.clone()))
        .or_else(|| f.service.as_ref().and_then(|s| s.region.clone()));

    // No decoded request: an encrypted connection, named by SNI or IP.
    if req.is_none() || !(f.kind.is_http() && f.kind != FlowKind::AccessLog) {
        let name = f
            .service
            .as_ref()
            .filter(|s| s.category == ServiceCategory::Aws)
            .or(host_service.as_ref())?
            .name
            .clone();
        call.service = name.strip_prefix("AWS ").unwrap_or(&name).to_string();
        call.encrypted = true;
        return Some(call);
    }

    let mut id = endpoint_id.clone().or_else(|| call.signing_name.clone());
    if let Some(t) = target
        && let Some((prefix, op)) = t.split_once('.')
    {
        call.operation = Some(op.to_string());
        call.protocol = AwsProtocol::Json;
        if id.is_none() {
            id = target_service(prefix).map(str::to_string);
        }
    }
    let id = id.unwrap_or_default();
    call.service = match (&host_service, endpoint_id.is_some()) {
        (Some(s), true) => s.name.strip_prefix("AWS ").unwrap_or(&s.name).to_string(),
        _ if !id.is_empty() => display_name(&id),
        _ => "AWS".to_string(),
    };

    let method = req.and_then(|m| m.method.as_deref()).unwrap_or("");
    let path = req.and_then(|m| m.path.as_deref()).unwrap_or("");
    let req_body = req.and_then(|m| m.body_preview.as_deref()).unwrap_or("");
    let resp = f.response.as_ref();
    let resp_text = resp.and_then(|m| m.body_preview.as_deref()).unwrap_or("");
    let req_json = body_json(req);
    let resp_json = body_json(resp);

    // Query protocol: `Action=` in a form body or the query string.
    if call.operation.is_none() {
        // A form body by its type, or by its shape when the type is
        // missing (some SDKs and hand-signed requests leave it out).
        let form = if header(req, "content-type")
            .is_some_and(|c| c.contains("x-www-form-urlencoded"))
            || (req_body.starts_with("Action=") && !req_body.contains(char::is_whitespace))
        {
            form_pairs(req_body)
        } else {
            Vec::new()
        };
        let query = path
            .split_once('?')
            .map(|(_, q)| form_pairs(q))
            .unwrap_or_default();
        if let Some((_, action)) = form.iter().chain(&query).find(|(k, _)| k == "Action") {
            call.operation = Some(action.clone());
            call.protocol = AwsProtocol::Query;
            for (k, label) in [
                ("RoleArn", "role"),
                ("TopicArn", "topic"),
                ("QueueUrl", "queue"),
                ("StackName", "stack"),
                ("RoleName", "role"),
                ("UserName", "user"),
                ("InstanceId.1", "instance"),
                ("TargetArn", "target"),
            ] {
                if let Some((_, v)) = form.iter().chain(&query).find(|(n, _)| n == k) {
                    call.resource(label, v.clone());
                }
            }
            if let Some(v) = form.iter().find(|(k, _)| k == "RoleSessionName") {
                call.detail("session name", v.1.clone());
            }
        }
    }
    if call.operation.is_none() {
        rest_operation(&mut call, &id, method, path, f, &host);
        if call.operation.is_some() || !id.is_empty() {
            call.protocol = if id == "s3" {
                AwsProtocol::RestXml
            } else if call.operation.is_some() {
                AwsProtocol::RestJson
            } else {
                AwsProtocol::Unknown
            };
        }
    }
    if call.protocol == AwsProtocol::Json
        && let Some(b) = &req_json
    {
        json_resources(&mut call, b);
    } else if call.protocol == AwsProtocol::Json {
        // A cut request body: the usual names, read from the text.
        for (k, label) in [("TableName", "table"), ("QueueUrl", "queue")] {
            if let Some(v) = json_string_in(req_body, k) {
                call.resource(label, v);
            }
        }
    }
    if id == "dynamodb" || call.signing_name.as_deref() == Some("dynamodb") {
        dynamodb(&mut call, req_json.as_ref(), resp_json.as_ref(), resp_text);
    }
    if id.starts_with("bedrock") {
        bedrock(&mut call, req_json.as_ref(), resp_json.as_ref(), f);
    }

    // The answer: request id, error, throttling.
    call.request_id = header(resp, "x-amzn-requestid")
        .or_else(|| header(resp, "x-amz-request-id"))
        .or_else(|| header(resp, "x-amzn-request-id"))
        .map(str::to_string)
        .or_else(|| xml_text(resp_text, "RequestId"));
    let status = resp.and_then(|m| m.status).unwrap_or(0);
    if status >= 400 {
        let code = header(resp, "x-amzn-errortype")
            .map(|t| t.split(':').next().unwrap_or(t).to_string())
            .or_else(|| {
                resp_json
                    .as_ref()
                    .and_then(|j| {
                        j.get("__type")
                            .or_else(|| j.get("code"))
                            .or_else(|| j.get("Code"))
                    })
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .or_else(|| json_string_in(resp_text, "__type"))
            .or_else(|| xml_text(resp_text, "Code"))
            .map(|c| c.rsplit('#').next().unwrap_or(&c).to_string());
        call.error_code = Some(code.unwrap_or_else(|| format!("HTTP {status}")));
        call.error_message = resp_json
            .as_ref()
            .and_then(|j| j.get("message").or_else(|| j.get("Message")))
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| json_string_in(resp_text, "message"))
            .or_else(|| json_string_in(resp_text, "Message"))
            .or_else(|| xml_text(resp_text, "Message"));
    }
    call.throttled = status == 429
        || call
            .error_code
            .as_deref()
            .is_some_and(|c| THROTTLING.iter().any(|t| t.eq_ignore_ascii_case(c)))
        || resp_text
            .lines()
            .any(|l| l.starts_with("exception throttlingException"));
    if let Some(r) = header(req, "amz-sdk-request") {
        for part in r.split(';') {
            match part.trim().split_once('=') {
                Some(("attempt", n)) => call.attempt = n.trim().parse().ok(),
                Some(("max", n)) => call.max_attempts = n.trim().parse().ok(),
                _ => {}
            }
        }
    }
    call.sdk = header(req, "user-agent").and_then(sdk_name);
    Some(call)
}

/// The SDK named first in a User-Agent.
fn sdk_name(ua: &str) -> Option<String> {
    ua.split_whitespace()
        .find(|t| {
            let l = t.to_ascii_lowercase();
            l.starts_with("boto3/")
                || l.starts_with("botocore/")
                || l.starts_with("aws-cli/")
                || l.starts_with("aws-sdk-")
                || l.starts_with("aws-chalice/")
        })
        .map(str::to_string)
}

/// Calls per service and operation, for a summary.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AwsOpStats {
    pub service: String,
    /// Empty when the contents were encrypted.
    pub operation: String,
    pub calls: u64,
    pub errors: u64,
    pub throttled: u64,
    /// Calls that were retries (attempt above 1).
    pub retries: u64,
    pub total_ms: u64,
    pub max_ms: u64,
    pub bytes_in: u64,
    pub bytes_out: u64,
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    /// Regions seen, sorted.
    #[serde(default)]
    pub regions: Vec<String>,
    /// Resources seen (at most 5), sorted.
    #[serde(default)]
    pub resources: Vec<String>,
}

/// AWS calls of a session, summed up.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AwsSummary {
    pub calls: u64,
    pub errors: u64,
    pub throttled: u64,
    pub retries: u64,
    /// Calls whose contents were not seen (TLS not decrypted).
    pub encrypted: u64,
    pub total_ms: u64,
    /// By service and operation, most calls first.
    pub by_operation: Vec<AwsOpStats>,
}

impl AwsSummary {
    /// `10 calls · 4 errors · 1 throttled · 1 retry · 3.2s in all`; encrypted
    /// connections are counted apart (each may carry many calls).
    pub fn line(&self) -> String {
        let s = self;
        let calls = s.calls - s.encrypted;
        let plural =
            |n: u64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let mut parts = Vec::new();
        if calls > 0 || s.encrypted == 0 {
            parts.push(plural(calls, "call", "calls"));
            parts.push(plural(s.errors, "error", "errors"));
            parts.push(format!("{} throttled", s.throttled));
            parts.push(plural(s.retries, "retry", "retries"));
        }
        if s.encrypted > 0 {
            parts.push(plural(
                s.encrypted,
                "encrypted connection",
                "encrypted connections",
            ));
        }
        parts.push(format!(
            "{} in all",
            crate::table::human_duration(s.total_ms)
        ));
        parts.join(" · ")
    }
}

/// Sum up the AWS calls among `flows` (those with [`Flow::aws`]).
pub fn summarize<'a>(flows: impl IntoIterator<Item = &'a Flow>) -> AwsSummary {
    let mut s = AwsSummary::default();
    let mut by: BTreeMap<(String, String), AwsOpStats> = BTreeMap::new();
    for f in flows {
        let Some(a) = f.aws.as_deref() else { continue };
        let ms = f.end_ms.map(|e| e.saturating_sub(f.ts_ms)).unwrap_or(0);
        let op = a.operation.clone().unwrap_or_default();
        let e = by
            .entry((a.service.clone(), op.clone()))
            .or_insert_with(|| AwsOpStats {
                service: a.service.clone(),
                operation: op,
                ..AwsOpStats::default()
            });
        e.calls += 1;
        e.errors += u64::from(a.failed());
        e.throttled += u64::from(a.throttled);
        e.retries += u64::from(a.attempt.is_some_and(|n| n > 1));
        e.total_ms += ms;
        e.max_ms = e.max_ms.max(ms);
        e.bytes_in += f.bytes_in;
        e.bytes_out += f.bytes_out;
        e.input_tokens += a.input_tokens.unwrap_or(0);
        e.output_tokens += a.output_tokens.unwrap_or(0);
        if let Some(r) = &a.region
            && !e.regions.contains(r)
        {
            e.regions.push(r.clone());
            e.regions.sort();
        }
        if let Some(r) = &a.resource
            && !e.resources.contains(r)
            && e.resources.len() < 5
        {
            e.resources.push(r.clone());
            e.resources.sort();
        }
        s.calls += 1;
        s.errors += u64::from(a.failed());
        s.throttled += u64::from(a.throttled);
        s.retries += u64::from(a.attempt.is_some_and(|n| n > 1));
        s.encrypted += u64::from(a.encrypted);
        s.total_ms += ms;
    }
    s.by_operation = by.into_values().collect();
    s.by_operation
        .sort_by(|a, b| b.calls.cmp(&a.calls).then(a.service.cmp(&b.service)));
    s
}

/// Columns of the AWS table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AwsColumn {
    Time,
    Service,
    Operation,
    Resource,
    Region,
    Status,
    Duration,
    Attempt,
    BytesIn,
    BytesOut,
    RequestId,
}

/// A row of the AWS table: a flow with [`Flow::aws`] set.
#[derive(Clone, Debug, PartialEq)]
pub struct AwsRow {
    pub flow: Flow,
    /// Made from a polled connection (reduced mode): ids are kept apart
    /// from flow ids.
    pub from_connection: bool,
}

impl AwsRow {
    /// The flow's AWS call (always set for rows made by [`AwsRow::new`]).
    pub fn call(&self) -> &AwsCall {
        static EMPTY: std::sync::OnceLock<AwsCall> = std::sync::OnceLock::new();
        self.flow
            .aws
            .as_deref()
            .unwrap_or_else(|| EMPTY.get_or_init(AwsCall::default))
    }

    /// A row for a flow that is an AWS call; `None` otherwise.
    pub fn new(flow: &Flow) -> Option<AwsRow> {
        flow.aws.is_some().then(|| AwsRow {
            flow: flow.clone(),
            from_connection: false,
        })
    }

    /// A row for a polled connection to AWS (reduced mode: no packet
    /// capture, so only the host, region and byte counts are known).
    pub fn from_connection(c: &crate::model::Connection) -> Option<AwsRow> {
        // A connection to earwig's proxy on loopback carries the upstream
        // host's name; the proxy's decrypted flow is that call already.
        if c.remote.ip().is_loopback() {
            return None;
        }
        let mut f = Flow::from_connection(c);
        f.aws = analyze(&f).map(Box::new);
        f.aws.as_ref()?;
        Some(AwsRow {
            flow: f,
            from_connection: true,
        })
    }

    /// The Status cell: `200`, `400 ValidationException`, `throttled`.
    pub fn status(&self) -> String {
        let a = self.call();
        if a.encrypted {
            return "encrypted".into();
        }
        let st = self
            .flow
            .response
            .as_ref()
            .and_then(|r| r.status)
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                if self.flow.end_ms.is_none() {
                    "…".into()
                } else {
                    String::new()
                }
            });
        // Short enough for the column: `400 throttled`, `400
        // ConditionalCheckFailed`; the details and search have the full code.
        match &a.error_code {
            _ if a.throttled => format!("{st} throttled").trim().to_string(),
            Some(c) if c != &format!("HTTP {st}") => {
                let c = c
                    .strip_suffix("Exception")
                    .filter(|c| !c.is_empty())
                    .unwrap_or(c);
                format!("{st} {c}").trim().to_string()
            }
            _ => st,
        }
    }
}

impl Tabular for AwsRow {
    type Column = AwsColumn;

    // A row is its flow: the same budget, the same detail to drop.
    const BYTE_BUDGET: usize = crate::table::FLOW_BYTES;

    fn heap_bytes(&self) -> usize {
        self.flow.heap_bytes()
    }

    fn shed_detail(&mut self) -> bool {
        self.flow.shed_detail()
    }

    fn touched_ms(&self) -> Option<crate::model::Millis> {
        self.flow.touched_ms()
    }

    fn columns() -> &'static [AwsColumn] {
        use AwsColumn::*;
        &[
            Time, Service, Operation, Status, Duration, Resource, Region, Attempt, BytesIn,
            BytesOut, RequestId,
        ]
    }

    fn column_title(col: AwsColumn) -> &'static str {
        match col {
            AwsColumn::Time => "Time",
            AwsColumn::Service => "Service",
            AwsColumn::Operation => "Operation",
            AwsColumn::Resource => "Resource",
            AwsColumn::Region => "Region",
            AwsColumn::Status => "Status",
            AwsColumn::Duration => "Duration",
            AwsColumn::Attempt => "Attempt",
            AwsColumn::BytesIn => "Bytes in",
            AwsColumn::BytesOut => "Bytes out",
            AwsColumn::RequestId => "Request id",
        }
    }

    fn row_id(&self) -> u64 {
        if self.from_connection {
            self.flow.id | (1 << 62)
        } else {
            self.flow.id
        }
    }

    fn cell(&self, col: AwsColumn, now_ms: crate::model::Millis) -> String {
        let a = self.call();
        match col {
            AwsColumn::Time => clock(self.flow.ts_ms),
            AwsColumn::Service => a.service.clone(),
            AwsColumn::Operation => match (&a.operation, a.encrypted) {
                (Some(op), _) => op.clone(),
                (None, true) => "(encrypted)".into(),
                (None, false) => String::new(),
            },
            AwsColumn::Resource => a.resource.clone().unwrap_or_default(),
            AwsColumn::Region => a.region.clone().unwrap_or_default(),
            AwsColumn::Status => self.status(),
            AwsColumn::Duration => {
                if self.flow.kind.is_http() && self.flow.end_ms.is_none() {
                    String::new()
                } else {
                    human_duration(self.flow.duration_ms(now_ms))
                }
            }
            AwsColumn::Attempt => match (a.attempt, a.max_attempts) {
                (Some(n), Some(m)) => format!("{n}/{m}"),
                (Some(n), None) => n.to_string(),
                _ => String::new(),
            },
            AwsColumn::BytesIn => human_bytes(self.flow.bytes_in),
            AwsColumn::BytesOut => human_bytes(self.flow.bytes_out),
            AwsColumn::RequestId => a.request_id.clone().unwrap_or_default(),
        }
    }

    fn sort_key(&self, col: AwsColumn, now_ms: crate::model::Millis) -> SortKey {
        let a = self.call();
        match col {
            AwsColumn::Time => SortKey::Num(self.flow.ts_ms as i64),
            AwsColumn::Duration => SortKey::Num(self.flow.duration_ms(now_ms) as i64),
            AwsColumn::BytesIn => SortKey::Num(self.flow.bytes_in as i64),
            AwsColumn::BytesOut => SortKey::Num(self.flow.bytes_out as i64),
            AwsColumn::Attempt => match a.attempt {
                Some(n) => SortKey::Num(i64::from(n)),
                None => SortKey::Missing,
            },
            AwsColumn::Status => match self.flow.response.as_ref().and_then(|r| r.status) {
                Some(s) => SortKey::Num(i64::from(s)),
                None => SortKey::Missing,
            },
            other => {
                let t = self.cell(other, now_ms);
                if t.is_empty() {
                    SortKey::Missing
                } else {
                    SortKey::Text(t.to_lowercase())
                }
            }
        }
    }

    fn search_text(&self, now_ms: crate::model::Millis) -> String {
        let a = self.call();
        let mut s = Self::columns()
            .iter()
            .map(|c| self.cell(*c, now_ms))
            .collect::<Vec<_>>()
            .join(" ");
        for (k, v) in a.resources.iter().chain(&a.details) {
            s.push_str(&format!(" {k}: {v}"));
        }
        for x in [&a.error_message, &a.sdk, &a.signing_name, &a.error_code]
            .into_iter()
            .flatten()
        {
            s.push(' ');
            s.push_str(x);
        }
        if a.throttled {
            s.push_str(" throttled");
        }
        if a.failed() {
            s.push_str(" error failed");
        }
        if a.attempt.is_some_and(|n| n > 1) {
            s.push_str(" retry");
        }
        s
    }
}

/// The AWS call as lines for a details pane.
pub fn call_text(a: &AwsCall) -> String {
    let mut s = format!("── AWS {} ──\n", a.title());
    if a.encrypted {
        s.push_str(
            "contents encrypted: only the service and region from the server name are known.\n\
             Launch with \"Decrypt HTTPS\" (`earwig run --proxy`) to see the operation, \
             resources, errors and request ids.\n",
        );
    }
    let mut line = |k: &str, v: &str| s.push_str(&format!("{k:<15} {v}\n"));
    if let Some(r) = &a.region {
        line("region", r);
    }
    if a.protocol != AwsProtocol::Unknown {
        line("protocol", a.protocol.as_str());
    }
    if let Some(n) = &a.signing_name {
        line("signed for", n);
    }
    for (k, v) in &a.resources {
        line(k, v);
    }
    if let Some(n) = &a.request_id {
        line("request id", n);
    }
    if let Some(c) = &a.error_code {
        line("error", c);
    }
    if let Some(m) = &a.error_message {
        line("message", m);
    }
    if a.throttled {
        line("throttled", "yes");
    }
    if let Some(n) = a.attempt {
        let t = match a.max_attempts {
            Some(m) => format!("{n} of {m}{}", if n > 1 { " (a retry)" } else { "" }),
            None => n.to_string(),
        };
        line("attempt", &t);
    }
    if let Some(n) = a.input_tokens {
        line("input tokens", &n.to_string());
    }
    if let Some(n) = a.output_tokens {
        line("output tokens", &n.to_string());
    }
    if let Some(c) = &a.consumed_capacity {
        line("capacity used", c);
    }
    if let Some(n) = a.item_count {
        line("items", &n.to_string());
    }
    for (k, v) in &a.details {
        line(k, v);
    }
    if let Some(n) = &a.sdk {
        line("sdk", n);
    }
    s
}

#[cfg(test)]
mod tests;
