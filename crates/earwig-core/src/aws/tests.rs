//! Fixtures, by protocol. Those marked REAL are flows earwig recorded
//! through its proxy from real AWS (Bedrock in us-east-1, December 2026),
//! as redacted in the export; the others are built from the wire examples
//! in AWS's API references and are fixtures only.

use super::*;
use crate::model::{Direction, Protocol, Service};

fn msg(req: bool, first: (&str, &str), headers: &[(&str, &str)], body: &str) -> HttpMessage {
    HttpMessage {
        is_request: req,
        method: req.then(|| first.0.to_string()),
        path: req.then(|| first.1.to_string()),
        status: (!req).then(|| first.0.parse().unwrap_or(0)),
        version: "HTTP/1.1".into(),
        headers: headers
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        body_len: Some(body.len() as u64),
        body_preview: (!body.is_empty()).then(|| body.to_string()),
        complete: true,
        ..HttpMessage::default()
    }
}

fn flow(host: &str, req: HttpMessage, resp: Option<HttpMessage>) -> Flow {
    Flow {
        id: 1,
        ts_ms: 1_000,
        end_ms: Some(1_250),
        protocol: Protocol::Tcp,
        direction: Direction::Outbound,
        kind: FlowKind::Http,
        host: (!host.is_empty()).then(|| host.to_string()),
        service: crate::services::aws_service(host),
        http: Some(req),
        response: resp,
        proxied: true,
        decrypted: true,
        bytes_in: 300,
        bytes_out: 200,
        ..Flow::default()
    }
}

/// The scope survives redaction ([`crate::redact`]); the key id does not.
const AUTH_DDB: &str = "AWS4-HMAC-SHA256 Credential=[redacted, 20 chars]/20240101/us-west-2/dynamodb/aws4_request, SignedHeaders=host;x-amz-date;x-amz-target, Signature=[redacted, 64 chars]";

#[test]
fn real_bedrock_converse() {
    // REAL: flowsmith's llm_executor node (boto3) through earwig's proxy.
    let req = msg(
        true,
        (
            "POST",
            "/model/us.anthropic.claude-haiku-4-5-20251001-v1%3A0/converse",
        ),
        &[
            ("Host", "bedrock-runtime.us-east-1.amazonaws.com"),
            ("Content-Type", "application/json"),
            (
                "User-Agent",
                "Boto3/1.43.88 md/Botocore#1.43.88 ua/2.1 os/macos#27.0.0 md/arch#arm64 lang/python#3.13.5",
            ),
            ("X-Amz-Date", "20261219T053941Z"),
            ("Authorization", "AWS4-HMAC-SHA256 [redacted, 191 chars]"),
            (
                "amz-sdk-invocation-id",
                "71752655-7e5c-4f57-a1ac-611242e838ea",
            ),
            ("amz-sdk-request", "attempt=1"),
        ],
        r#"{"messages": [{"role": "user", "content": [{"text": "What is 2 plus 3?"}]}], "system": [{"text": "Answer in at most five words."}], "inferenceConfig": {"maxTokens": 24}}"#,
    );
    let resp = msg(
        false,
        ("200", ""),
        &[
            ("Content-Type", "application/json"),
            ("x-amzn-RequestId", "5450e128-72ba-49a4-8901-161312f72683"),
        ],
        r#"{"metrics":{"latencyMs":437},"output":{"message":{"content":[{"text":"Five."}],"role":"assistant"}},"stopReason":"end_turn","usage":{"cacheReadInputTokenCount":0,"cacheReadInputTokens":0,"cacheWriteInputTokenCount":0,"cacheWriteInputTokens":0,"inputTokens":23,"outputTokens":5,"serverToolUsage":{},"totalTokens":28}}"#,
    );
    let a = analyze(&flow(
        "bedrock-runtime.us-east-1.amazonaws.com",
        req,
        Some(resp),
    ))
    .unwrap();
    assert_eq!(a.service, "Bedrock Runtime");
    assert_eq!(a.operation.as_deref(), Some("Converse"));
    assert_eq!(a.region.as_deref(), Some("us-east-1"));
    assert_eq!(a.protocol, AwsProtocol::RestJson);
    assert_eq!(
        a.resource.as_deref(),
        Some("us.anthropic.claude-haiku-4-5-20251001-v1:0")
    );
    assert_eq!(
        a.request_id.as_deref(),
        Some("5450e128-72ba-49a4-8901-161312f72683")
    );
    assert_eq!((a.input_tokens, a.output_tokens), (Some(23), Some(5)));
    assert_eq!((a.attempt, a.max_attempts), (Some(1), None));
    assert_eq!(a.sdk.as_deref(), Some("Boto3/1.43.88"));
    assert!(
        a.details
            .contains(&("stop reason".into(), "end_turn".into()))
    );
    assert!(a.details.contains(&("max tokens".into(), "24".into())));
    assert!(
        a.details
            .contains(&("latency (AWS)".into(), "437 ms".into()))
    );
    assert!(!a.failed() && !a.throttled && !a.encrypted);
}

#[test]
fn real_bedrock_converse_stream_decoded_events() {
    // REAL: ConverseStream's event stream, decoded by crate::body.
    let mut raw = Vec::new();
    for (kind, json) in [
        (
            "messageStart",
            r#"{"p":"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRST","role":"assistant"}"#,
        ),
        (
            "contentBlockDelta",
            r#"{"contentBlockIndex":0,"delta":{"text":"1"},"p":"abcdefghijklmnopqrstuvwxyzABCDE"}"#,
        ),
        (
            "contentBlockStop",
            r#"{"contentBlockIndex":0,"p":"abcdefghijklmnopqrstuvwxy"}"#,
        ),
        (
            "messageStop",
            r#"{"p":"abcdefghijklmnopqrstuvwxy","stopReason":"end_turn"}"#,
        ),
        (
            "metadata",
            r#"{"metrics":{"latencyMs":403},"p":"abcde","usage":{"inputTokens":19,"outputTokens":13,"serverToolUsage":{},"totalTokens":32}}"#,
        ),
    ] {
        raw.extend(event_frame(kind, json));
    }
    let text = crate::body::preview_text(&raw);
    let req = msg(
        true,
        (
            "POST",
            "/model/us.anthropic.claude-haiku-4-5-20251001-v1%3A0/converse-stream",
        ),
        &[("Host", "bedrock-runtime.us-east-1.amazonaws.com")],
        r#"{"messages": [{"role": "user", "content": [{"text": "Count from 1 to 5, digits only."}]}], "inferenceConfig": {"maxTokens": 24}}"#,
    );
    let resp = msg(
        false,
        ("200", ""),
        &[
            ("Content-Type", "application/vnd.amazon.eventstream"),
            ("x-amzn-RequestId", "3fdf7fdf-200d-4413-9342-f146eb2581ca"),
        ],
        &text,
    );
    let a = analyze(&flow(
        "bedrock-runtime.us-east-1.amazonaws.com",
        req,
        Some(resp),
    ))
    .unwrap();
    assert_eq!(a.operation.as_deref(), Some("ConverseStream"));
    assert_eq!((a.input_tokens, a.output_tokens), (Some(19), Some(13)));
    assert!(
        a.details.contains(&("events".into(), "5".into())),
        "{:?}",
        a.details
    );
    assert!(
        a.details
            .contains(&("stop reason".into(), "end_turn".into()))
    );
}

fn event_frame(kind: &str, json: &str) -> Vec<u8> {
    let headers = [
        (":event-type", kind),
        (":content-type", "application/json"),
        (":message-type", "event"),
    ];
    let mut h = Vec::new();
    for (k, v) in headers {
        h.push(k.len() as u8);
        h.extend_from_slice(k.as_bytes());
        h.push(7);
        h.extend_from_slice(&(v.len() as u16).to_be_bytes());
        h.extend_from_slice(v.as_bytes());
    }
    let total = 12 + h.len() + json.len() + 4;
    let mut f = Vec::new();
    f.extend_from_slice(&(total as u32).to_be_bytes());
    f.extend_from_slice(&(h.len() as u32).to_be_bytes());
    let mut c = flate2::Crc::new();
    c.update(&f);
    f.extend_from_slice(&c.sum().to_be_bytes());
    f.extend_from_slice(&h);
    f.extend_from_slice(json.as_bytes());
    let mut c = flate2::Crc::new();
    c.update(&f);
    f.extend_from_slice(&c.sum().to_be_bytes());
    f
}

#[test]
fn bedrock_validation_error_from_error_type_header() {
    // Fixture: what Bedrock answers for an unknown model id.
    let req = msg(
        true,
        ("POST", "/model/anthropic.no-such-model/converse"),
        &[],
        r#"{"messages":[]}"#,
    );
    let resp = msg(
        false,
        ("400", ""),
        &[
            (
                "x-amzn-ErrorType",
                "ValidationException:http://internal.amazon.com/coral/com.amazon.bedrock/",
            ),
            ("x-amzn-RequestId", "req-1"),
        ],
        r#"{"message":"The provided model identifier is invalid."}"#,
    );
    let a = analyze(&flow(
        "bedrock-runtime.us-west-2.amazonaws.com",
        req,
        Some(resp),
    ))
    .unwrap();
    assert_eq!(a.error_code.as_deref(), Some("ValidationException"));
    assert_eq!(
        a.error_message.as_deref(),
        Some("The provided model identifier is invalid.")
    );
    assert!(a.failed() && !a.throttled);
    let row = AwsRow::new(&Flow {
        aws: Some(Box::new(a)),
        ..flow(
            "bedrock-runtime.us-west-2.amazonaws.com",
            msg(true, ("POST", "/"), &[], ""),
            Some(msg(false, ("400", ""), &[], "")),
        )
    })
    .unwrap();
    assert_eq!(row.cell(AwsColumn::Status, 0), "400 Validation");
}

#[test]
fn dynamodb_query_with_key_condition_capacity_and_counts() {
    // Fixture: the Query example of the DynamoDB API reference.
    let req = msg(
        true,
        ("POST", "/"),
        &[
            ("Host", "dynamodb.us-west-2.amazonaws.com"),
            ("X-Amz-Target", "DynamoDB_20120810.Query"),
            ("Content-Type", "application/x-amz-json-1.0"),
            ("Authorization", AUTH_DDB),
            ("amz-sdk-request", "attempt=1; max=3"),
        ],
        r##"{"TableName":"Reply","IndexName":"PostedBy-Index","Limit":3,"ConsistentRead":true,"ProjectionExpression":"Id, PostedBy, ReplyDateTime","KeyConditionExpression":"Id = :v1 AND #p BETWEEN :v2a AND :v2b","ExpressionAttributeNames":{"#p":"PostedBy"},"ExpressionAttributeValues":{":v1":{"S":"Amazon DynamoDB#DynamoDB Thread 1"},":v2a":{"S":"User A"},":v2b":{"S":"User C"}},"ReturnConsumedCapacity":"TOTAL"}"##,
    );
    let resp = msg(
        false,
        ("200", ""),
        &[("x-amzn-RequestId", "ABCD1234")],
        r#"{"ConsumedCapacity":{"CapacityUnits":1,"TableName":"Reply"},"Count":2,"Items":[{"PostedBy":{"S":"User A"}},{"PostedBy":{"S":"User B"}}],"ScannedCount":2}"#,
    );
    let a = analyze(&flow("dynamodb.us-west-2.amazonaws.com", req, Some(resp))).unwrap();
    assert_eq!(a.service, "DynamoDB");
    assert_eq!(a.operation.as_deref(), Some("Query"));
    assert_eq!(a.protocol, AwsProtocol::Json);
    assert_eq!(a.signing_name.as_deref(), Some("dynamodb"));
    assert_eq!(a.resource.as_deref(), Some("Reply"));
    assert!(
        a.resources
            .contains(&("index".into(), "PostedBy-Index".into()))
    );
    assert_eq!(a.consumed_capacity.as_deref(), Some("1"));
    assert_eq!(a.item_count, Some(2));
    assert!(a.details.contains(&(
        "key condition".into(),
        r##"Id = "Amazon DynamoDB#DynamoDB Thread 1" AND PostedBy BETWEEN "User A" AND "User C""##.into()
    )), "{:?}", a.details);
    assert!(a.details.contains(&("scanned".into(), "2".into())));
    assert!(
        a.details
            .contains(&("consistent read".into(), "yes".into()))
    );
    assert_eq!((a.attempt, a.max_attempts), (Some(1), Some(3)));
}

#[test]
fn dynamodb_throttled_retry_and_conditional_failure() {
    // Fixtures: a throttled PutItem retried by the SDK, and a failed
    // condition. DynamoDB errors are `__type` with a namespace.
    let put = |attempt: &str, status: &str, body: &str| {
        flow(
            "dynamodb.eu-west-1.amazonaws.com",
            msg(
                true,
                ("POST", "/"),
                &[
                    ("X-Amz-Target", "DynamoDB_20120810.PutItem"),
                    ("amz-sdk-request", attempt),
                ],
                r#"{"TableName":"Orders","Item":{"pk":{"S":"order#1"}},"ConditionExpression":"attribute_not_exists(pk)"}"#,
            ),
            Some(msg(false, (status, ""), &[], body)),
        )
    };
    let a = analyze(&put(
        "attempt=2; max=3",
        "400",
        r#"{"__type":"com.amazonaws.dynamodb.v20120810#ProvisionedThroughputExceededException","message":"The level of configured provisioned throughput for the table was exceeded."}"#,
    ))
    .unwrap();
    assert_eq!(
        a.error_code.as_deref(),
        Some("ProvisionedThroughputExceededException")
    );
    assert!(a.throttled && a.failed());
    assert_eq!(a.attempt, Some(2));
    assert_eq!(a.resource.as_deref(), Some("Orders"));
    let b = analyze(&put(
        "attempt=1; max=3",
        "400",
        r#"{"__type":"com.amazonaws.dynamodb.v20120810#ConditionalCheckFailedException","message":"The conditional request failed"}"#,
    ))
    .unwrap();
    assert_eq!(
        b.error_code.as_deref(),
        Some("ConditionalCheckFailedException")
    );
    assert!(!b.throttled);
    assert!(
        b.details
            .contains(&("condition".into(), "attribute_not_exists(pk)".into()))
    );
    let ok = analyze(&put("attempt=3; max=3", "200", "{}")).unwrap();
    let s = summarize(
        [a, b, ok]
            .into_iter()
            .map(|c| Flow {
                aws: Some(Box::new(c)),
                ..Flow::default()
            })
            .collect::<Vec<_>>()
            .iter(),
    );
    assert_eq!((s.calls, s.errors, s.throttled, s.retries), (3, 2, 1, 2));
    assert_eq!(
        s.line(),
        "3 calls · 2 errors · 1 throttled · 2 retries · 0ms in all"
    );
    assert_eq!(s.by_operation.len(), 1);
    assert_eq!(s.by_operation[0].operation, "PutItem");
}

#[test]
fn dynamodb_get_item_and_batch_write() {
    let get = analyze(&flow(
        "dynamodb.us-east-1.amazonaws.com",
        msg(
            true,
            ("POST", "/"),
            &[("X-Amz-Target", "DynamoDB_20120810.GetItem")],
            r#"{"TableName":"Thread","Key":{"ForumName":{"S":"Amazon DynamoDB"},"Subject":{"S":"How do I update multiple items?"}},"ReturnConsumedCapacity":"TOTAL"}"#,
        ),
        Some(msg(
            false,
            ("200", ""),
            &[],
            r#"{"ConsumedCapacity":{"CapacityUnits":0.5,"TableName":"Thread"},"Item":{"Tags":{"SS":["Update","Multiple Items"]}}}"#,
        )),
    ))
    .unwrap();
    assert!(get.resources.contains(&(
        "key".into(),
        "ForumName=Amazon DynamoDB, Subject=How do I update multiple items?".into()
    )));
    assert_eq!(get.consumed_capacity.as_deref(), Some("0.5"));
    assert_eq!(get.item_count, Some(1));
    let batch = analyze(&flow(
        "dynamodb.us-east-1.amazonaws.com",
        msg(
            true,
            ("POST", "/"),
            &[("X-Amz-Target", "DynamoDB_20120810.BatchWriteItem")],
            r#"{"RequestItems":{"Forum":[{"PutRequest":{"Item":{"Name":{"S":"A"}}}},{"PutRequest":{"Item":{"Name":{"S":"B"}}}}],"Thread":[{"DeleteRequest":{"Key":{"Id":{"S":"1"}}}}]},"ReturnConsumedCapacity":"INDEXES"}"#,
        ),
        Some(msg(
            false,
            ("200", ""),
            &[],
            r#"{"ConsumedCapacity":[{"CapacityUnits":2,"TableName":"Forum"},{"CapacityUnits":1.5,"TableName":"Thread"}],"UnprocessedItems":{"Thread":[{}]}}"#,
        )),
    ))
    .unwrap();
    assert_eq!(batch.resource.as_deref(), Some("Forum"));
    assert!(batch.resources.contains(&("table".into(), "Thread".into())));
    assert_eq!(batch.consumed_capacity.as_deref(), Some("3.5"));
    assert!(batch.details.contains(&("Forum items".into(), "2".into())));
    assert!(
        batch
            .details
            .contains(&("unprocessed".into(), "1 table(s)".into()))
    );
}

#[test]
fn dynamodb_local_is_recognised_by_its_signature() {
    // Fixture: DynamoDB Local on localhost:8000, seen through the tap.
    let mut f = flow(
        "",
        msg(
            true,
            ("POST", "/"),
            &[
                ("Host", "localhost:8000"),
                ("X-Amz-Target", "DynamoDB_20120810.Scan"),
                ("Authorization", AUTH_DDB),
            ],
            r#"{"TableName":"Local","Segment":0,"TotalSegments":4}"#,
        ),
        Some(msg(
            false,
            ("200", ""),
            &[],
            r#"{"Count":0,"Items":[],"ScannedCount":0}"#,
        )),
    );
    f.service = None;
    let a = analyze(&f).unwrap();
    assert_eq!(
        (a.service.as_str(), a.operation.as_deref()),
        ("DynamoDB", Some("Scan"))
    );
    assert_eq!(a.region.as_deref(), Some("us-west-2"));
    assert!(a.details.contains(&("segment".into(), "0/4".into())));
    // Plain local HTTP without AWS markers is not AWS.
    let plain = flow(
        "",
        msg(
            true,
            ("POST", "/invocations"),
            &[("Host", "127.0.0.1:8080")],
            "{}",
        ),
        None,
    );
    assert_eq!(analyze(&plain), None);
}

#[test]
fn s3_rest_xml_object_and_list_and_error() {
    // Fixtures: virtual-hosted GetObject failing with NoSuchKey, and a
    // path-style ListObjectsV2.
    let get = analyze(&flow(
        "my-bucket.s3.us-east-2.amazonaws.com",
        msg(true, ("GET", "/photos/2024/cat.jpg"), &[], ""),
        Some(msg(
            false,
            ("404", ""),
            &[("x-amz-request-id", "4442587FB7D0A2F9")],
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Error><Code>NoSuchKey</Code><Message>The resource you requested does not exist</Message><Resource>/photos/2024/cat.jpg</Resource><RequestId>4442587FB7D0A2F9</RequestId></Error>",
        )),
    ))
    .unwrap();
    assert_eq!(get.service, "S3");
    assert_eq!(get.operation.as_deref(), Some("GetObject"));
    assert_eq!(get.protocol, AwsProtocol::RestXml);
    assert_eq!(
        get.resource.as_deref(),
        Some("my-bucket/photos/2024/cat.jpg")
    );
    assert_eq!(get.error_code.as_deref(), Some("NoSuchKey"));
    assert_eq!(get.request_id.as_deref(), Some("4442587FB7D0A2F9"));
    let list = analyze(&flow(
        "s3.us-east-1.amazonaws.com",
        msg(
            true,
            ("GET", "/examplebucket?list-type=2&prefix=logs%2F"),
            &[],
            "",
        ),
        Some(msg(
            false,
            ("200", ""),
            &[],
            "<ListBucketResult><Name>examplebucket</Name><KeyCount>2</KeyCount></ListBucketResult>",
        )),
    ))
    .unwrap();
    assert_eq!(list.operation.as_deref(), Some("ListObjectsV2"));
    assert_eq!(list.resource.as_deref(), Some("examplebucket"));
    assert_eq!(list.item_count, Some(2));
    assert!(list.details.contains(&("prefix".into(), "logs/".into())));
    let slow = analyze(&flow(
        "b.s3.amazonaws.com",
        msg(true, ("PUT", "/k"), &[], "x"),
        Some(msg(
            false,
            ("503", ""),
            &[],
            "<Error><Code>SlowDown</Code></Error>",
        )),
    ))
    .unwrap();
    assert_eq!(slow.operation.as_deref(), Some("PutObject"));
    assert!(slow.throttled);
}

#[test]
fn sts_query_protocol() {
    // Fixture: GetCallerIdentity as the AWS CLI sends it (Query protocol).
    let a = analyze(&flow(
        "sts.amazonaws.com",
        msg(
            true,
            ("POST", "/"),
            &[
                ("Content-Type", "application/x-www-form-urlencoded; charset=utf-8"),
                (
                    "Authorization",
                    "AWS4-HMAC-SHA256 Credential=[redacted, 20 chars]/20240101/us-east-1/sts/aws4_request, SignedHeaders=host, Signature=[redacted, 64 chars]",
                ),
                ("User-Agent", "aws-cli/2.17.0 md/awscrt#0.20.11 ua/2.0 os/macos#23.5.0"),
            ],
            "Action=GetCallerIdentity&Version=2011-06-15",
        ),
        Some(msg(
            false,
            ("200", ""),
            &[],
            "<GetCallerIdentityResponse xmlns=\"https://sts.amazonaws.com/doc/2011-06-15/\"><GetCallerIdentityResult><Arn>arn:aws:iam::123456789012:user/Alice</Arn><UserId>AIDACKCEVSQ6C2EXAMPLE</UserId><Account>123456789012</Account></GetCallerIdentityResult><ResponseMetadata><RequestId>01234567-89ab-cdef-0123-456789abcdef</RequestId></ResponseMetadata></GetCallerIdentityResponse>",
        )),
    ))
    .unwrap();
    assert_eq!(a.service, "STS");
    assert_eq!(a.operation.as_deref(), Some("GetCallerIdentity"));
    assert_eq!(a.protocol, AwsProtocol::Query);
    // Global endpoint: the region comes from the signature's scope.
    assert_eq!(a.region.as_deref(), Some("us-east-1"));
    assert_eq!(
        a.request_id.as_deref(),
        Some("01234567-89ab-cdef-0123-456789abcdef")
    );
    assert_eq!(a.sdk.as_deref(), Some("aws-cli/2.17.0"));
    // AssumeRole names the role.
    let b = analyze(&flow(
        "sts.us-west-2.amazonaws.com",
        msg(
            true,
            ("POST", "/"),
            &[("Content-Type", "application/x-www-form-urlencoded")],
            "Action=AssumeRole&RoleArn=arn%3Aaws%3Aiam%3A%3A123456789012%3Arole%2Fdemo&RoleSessionName=s1&Version=2011-06-15",
        ),
        None,
    ))
    .unwrap();
    assert_eq!(
        b.resource.as_deref(),
        Some("arn:aws:iam::123456789012:role/demo")
    );
    // No content type: a form body is still read by its shape.
    let c = analyze(&flow(
        "sts.amazonaws.com",
        msg(
            true,
            ("POST", "/"),
            &[],
            "Action=GetCallerIdentity&Version=2011-06-15",
        ),
        None,
    ))
    .unwrap();
    assert_eq!(c.operation.as_deref(), Some("GetCallerIdentity"));
}

#[test]
fn sqs_json_lambda_invoke_and_api_gateway() {
    let sqs = analyze(&flow(
        "sqs.us-east-1.amazonaws.com",
        msg(
            true,
            ("POST", "/"),
            &[("X-Amz-Target", "AmazonSQS.SendMessage")],
            r#"{"QueueUrl":"https://sqs.us-east-1.amazonaws.com/177715257436/MyQueue","MessageBody":"hi"}"#,
        ),
        Some(msg(false, ("200", ""), &[("x-amzn-RequestId", "r-sqs")], r#"{"MessageId":"m1"}"#)),
    ))
    .unwrap();
    assert_eq!(
        (sqs.service.as_str(), sqs.operation.as_deref()),
        ("SQS", Some("SendMessage"))
    );
    assert_eq!(
        sqs.resource.as_deref(),
        Some("https://sqs.us-east-1.amazonaws.com/177715257436/MyQueue")
    );
    let lambda = analyze(&flow(
        "lambda.us-east-1.amazonaws.com",
        msg(
            true,
            ("POST", "/2015-03-31/functions/cfaas-dispatcher/invocations"),
            &[("X-Amz-Invocation-Type", "RequestResponse")],
            r#"{"x":1}"#,
        ),
        Some(msg(
            false,
            ("200", ""),
            &[
                ("X-Amz-Function-Error", "Unhandled"),
                ("X-Amz-Executed-Version", "$LATEST"),
            ],
            r#"{"errorMessage":"boom","errorType":"Exception"}"#,
        )),
    ))
    .unwrap();
    assert_eq!(lambda.operation.as_deref(), Some("Invoke"));
    assert_eq!(lambda.resource.as_deref(), Some("cfaas-dispatcher"));
    assert_eq!(
        lambda.error_code.as_deref(),
        Some("FunctionError: Unhandled")
    );
    assert!(
        lambda
            .details
            .contains(&("invocation type".into(), "RequestResponse".into()))
    );
    let api = analyze(&flow(
        "abc123.execute-api.eu-central-1.amazonaws.com",
        msg(true, ("GET", "/prod/items?id=1"), &[], ""),
        Some(msg(false, ("200", ""), &[], "[]")),
    ))
    .unwrap();
    assert_eq!(api.service, "API Gateway");
    assert_eq!(api.operation.as_deref(), Some("GET /prod/items"));
    assert_eq!(api.resource.as_deref(), Some("abc123"));
}

#[test]
fn encrypted_tls_and_polled_connections_name_service_and_region_only() {
    let tls = Flow {
        kind: FlowKind::Tls,
        sni: Some("dynamodb.ap-southeast-2.amazonaws.com".into()),
        host: Some("dynamodb.ap-southeast-2.amazonaws.com".into()),
        service: crate::services::aws_service("dynamodb.ap-southeast-2.amazonaws.com"),
        ..Flow::default()
    };
    let a = analyze(&tls).unwrap();
    assert!(a.encrypted);
    assert_eq!(
        (
            a.service.as_str(),
            a.region.as_deref(),
            a.operation.as_deref()
        ),
        ("DynamoDB", Some("ap-southeast-2"), None)
    );
    let row = AwsRow::new(&Flow {
        aws: Some(Box::new(a.clone())),
        ..tls.clone()
    })
    .unwrap();
    assert_eq!(row.cell(AwsColumn::Operation, 0), "(encrypted)");
    assert_eq!(row.cell(AwsColumn::Status, 0), "encrypted");
    assert!(call_text(&a).contains("Decrypt HTTPS"));
    // An IP in AWS's ranges, no hostname: the service the ranges name.
    let by_ip = Flow {
        kind: FlowKind::Socket,
        service: Some(Service {
            name: "AWS EC2".into(),
            category: ServiceCategory::Aws,
            region: Some("us-east-1".into()),
        }),
        ..Flow::default()
    };
    let b = analyze(&by_ip).unwrap();
    assert_eq!(
        (b.service.as_str(), b.region.as_deref()),
        ("EC2", Some("us-east-1"))
    );
    // Not AWS at all.
    assert_eq!(
        analyze(&Flow {
            kind: FlowKind::Tls,
            sni: Some("example.com".into()),
            ..Flow::default()
        }),
        None
    );
}

#[test]
fn nothing_redacted_reaches_the_call_and_odd_input_is_safe() {
    // A secret-bearing response (STS credentials), redacted as the
    // decoder does before analysis: the call never holds the values.
    let body = "<AssumeRoleResponse><AssumeRoleResult><Credentials><AccessKeyId>ASIAEXAMPLEKEY000000</AccessKeyId><SecretAccessKey>wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY</SecretAccessKey><SessionToken>FwoGZXIvYXdzEXAMPLE</SessionToken></Credentials></AssumeRoleResult><ResponseMetadata><RequestId>rid</RequestId></ResponseMetadata></AssumeRoleResponse>";
    let redacted = crate::redact::redact_body(body).unwrap();
    let a = analyze(&flow(
        "sts.amazonaws.com",
        msg(
            true,
            ("POST", "/"),
            &[("Content-Type", "application/x-www-form-urlencoded")],
            "Action=AssumeRole&RoleArn=arn%3Aaws%3Aiam%3A%3A1%3Arole%2Fr&RoleSessionName=x",
        ),
        Some(msg(false, ("200", ""), &[], &redacted)),
    ))
    .unwrap();
    let json = serde_json::to_string(&a).unwrap();
    assert!(!json.contains("wJalr") && !json.contains("FwoG"), "{json}");
    assert_eq!(a.request_id.as_deref(), Some("rid"));
    // A redacted secret id is not shown as a resource.
    let sm = analyze(&flow(
        "secretsmanager.us-east-1.amazonaws.com",
        msg(
            true,
            ("POST", "/"),
            &[("X-Amz-Target", "secretsmanager.GetSecretValue")],
            r#"{"SecretId":"[redacted, 12 chars]"}"#,
        ),
        None,
    ))
    .unwrap();
    assert_eq!(sm.resource, None);
    // Cut and odd bodies never panic.
    for body in [
        "{",
        "{\"TableName\":\"T",
        "<Error><Code>",
        "Action=",
        "%",
        "%4",
        "{\"Key\":[]}",
    ] {
        for t in ["DynamoDB_20120810.Query", "x", ""] {
            let _ = analyze(&flow(
                "dynamodb.us-east-1.amazonaws.com",
                msg(true, ("POST", "/a%2"), &[("X-Amz-Target", t)], body),
                Some(msg(false, ("500", ""), &[], body)),
            ));
        }
    }
    assert_eq!(json_string_in(r#"{"TableName":"Cut"#, "TableName"), None);
    assert_eq!(pct_decode("a%2Fb%zz%", false), "a/b%zz%");
}

#[test]
fn connections_to_the_local_proxy_are_not_aws_rows() {
    // The proxy's loopback connection is named after the upstream host
    // (seen with real Bedrock traffic); the decrypted flow is the call.
    let mut c = crate::model::Connection {
        id: 1,
        pid: 27441,
        process: "python3.13".into(),
        protocol: Protocol::Tcp,
        local: "127.0.0.1:61000".parse().unwrap(),
        remote: "127.0.0.1:55827".parse().unwrap(),
        host: Some("bedrock-runtime.us-east-1.amazonaws.com".into()),
        host_source: None,
        service: crate::services::aws_service("bedrock-runtime.us-east-1.amazonaws.com"),
        state: crate::model::ConnState::Closed,
        direction: Direction::Outbound,
        bytes_in: Some(1800),
        bytes_out: Some(2100),
        first_seen_ms: 1,
        last_seen_ms: 2,
        closed_ms: Some(2),
    };
    assert!(AwsRow::from_connection(&c).is_none());
    c.remote = "52.95.120.4:443".parse().unwrap();
    let row = AwsRow::from_connection(&c).unwrap();
    assert!(row.call().encrypted);
    assert_eq!(row.call().service, "Bedrock Runtime");
}
