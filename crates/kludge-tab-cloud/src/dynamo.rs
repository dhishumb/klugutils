//! DynamoDB over its JSON API (`x-amz-target: DynamoDB_20120810.<Op>`),
//! signed with SigV4. Endpoint `https://dynamodb.<region>.amazonaws.com`
//! or `DYNAMODB_ENDPOINT` (DynamoDB Local).
//!
//! Items stay in DynamoDB JSON (`{"id": {"S": "a"}}`) on the trait, so a
//! put writes back exactly what was read; [`plain`] turns one into
//! ordinary JSON for display.

use serde_json::{Map, Value, json};

use crate::auth::BoxFut;
use crate::aws::{Access, AwsRequest, CloudResult, split_endpoint};

/// One page of `ListTables`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TablesPage {
    pub names: Vec<String>,
    /// `LastEvaluatedTableName`: start the next page here.
    pub next: Option<String>,
}

/// What `DescribeTable` says, trimmed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TableDesc {
    pub name: String,
    pub status: String,
    pub item_count: Option<u64>,
    /// `(attribute, HASH | RANGE)`, in key-schema order.
    pub keys: Vec<(String, String)>,
    /// The whole `Table` object, for the detail pane.
    pub raw: Value,
}

/// One page of `Scan` / `Query`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ItemsPage {
    /// Items in DynamoDB JSON.
    pub items: Vec<Value>,
    /// `LastEvaluatedKey`: pass back to continue.
    pub next: Option<Value>,
    pub count: u64,
    pub scanned: u64,
}

/// A `Query`: the key condition with its values.
#[derive(Clone, Debug, PartialEq)]
pub struct QuerySpec {
    /// `pk = :pk AND begins_with(sk, :p)`.
    pub key_condition: String,
    /// `{":pk": {"S": "a"}}`.
    pub values: Value,
    pub index: Option<String>,
}

/// The DynamoDB operations the view uses.
pub trait TableStore: Send + Sync {
    /// `ListTables` from `start`.
    fn list_tables<'a>(
        &'a self,
        a: &'a Access,
        start: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<TablesPage>>;
    /// `DescribeTable`.
    fn describe<'a>(&'a self, a: &'a Access, table: &'a str) -> BoxFut<'a, CloudResult<TableDesc>>;
    /// `Scan`, `limit` items from `start`.
    fn scan<'a>(
        &'a self,
        a: &'a Access,
        table: &'a str,
        limit: u32,
        start: Option<&'a Value>,
    ) -> BoxFut<'a, CloudResult<ItemsPage>>;
    /// `Query`, `limit` items from `start`.
    fn query<'a>(
        &'a self,
        a: &'a Access,
        table: &'a str,
        q: &'a QuerySpec,
        limit: u32,
        start: Option<&'a Value>,
    ) -> BoxFut<'a, CloudResult<ItemsPage>>;
    /// `GetItem` by its key attributes.
    fn get_item<'a>(
        &'a self,
        a: &'a Access,
        table: &'a str,
        key: &'a Value,
    ) -> BoxFut<'a, CloudResult<Option<Value>>>;
    /// `PutItem` (DynamoDB JSON).
    fn put_item<'a>(
        &'a self,
        a: &'a Access,
        table: &'a str,
        item: &'a Value,
    ) -> BoxFut<'a, CloudResult<()>>;
    /// `DeleteItem` by its key attributes.
    fn delete_item<'a>(
        &'a self,
        a: &'a Access,
        table: &'a str,
        key: &'a Value,
    ) -> BoxFut<'a, CloudResult<()>>;
}

fn parse(body: &str) -> CloudResult<Value> {
    serde_json::from_str(body).map_err(|e| format!("dynamodb: bad JSON: {e}"))
}

/// Parse a `ListTables` response.
pub fn parse_tables(body: &str) -> CloudResult<TablesPage> {
    let v = parse(body)?;
    Ok(TablesPage {
        names: v["TableNames"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|n| n.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
        next: v["LastEvaluatedTableName"].as_str().map(str::to_string),
    })
}

/// Parse a `DescribeTable` response.
pub fn parse_describe(body: &str) -> CloudResult<TableDesc> {
    let v = parse(body)?;
    let t = &v["Table"];
    if !t.is_object() {
        return Err("dynamodb: DescribeTable without a Table".into());
    }
    Ok(TableDesc {
        name: t["TableName"].as_str().unwrap_or_default().to_string(),
        status: t["TableStatus"].as_str().unwrap_or_default().to_string(),
        item_count: t["ItemCount"].as_u64(),
        keys: t["KeySchema"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|k| {
                        (
                            k["AttributeName"].as_str().unwrap_or_default().to_string(),
                            k["KeyType"].as_str().unwrap_or_default().to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default(),
        raw: t.clone(),
    })
}

/// Parse a `Scan` / `Query` response.
pub fn parse_items(body: &str) -> CloudResult<ItemsPage> {
    let v = parse(body)?;
    Ok(ItemsPage {
        items: v["Items"].as_array().cloned().unwrap_or_default(),
        next: v.get("LastEvaluatedKey").filter(|k| k.is_object()).cloned(),
        count: v["Count"].as_u64().unwrap_or(0),
        scanned: v["ScannedCount"].as_u64().unwrap_or(0),
    })
}

/// `Type: message` from an error body (`__type` is
/// `com.amazonaws.dynamodb.v20120810#ResourceNotFoundException`).
pub fn parse_error(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    let ty = v["__type"].as_str()?;
    let short = ty.rsplit('#').next().unwrap_or(ty);
    let msg = v["message"]
        .as_str()
        .or(v["Message"].as_str())
        .unwrap_or("");
    Some(format!("{short}: {msg}"))
}

/// The status line of a failed call: `dynamodb <status> <op>: <Code>:
/// <message> (request id <id>)`, the id from `x-amzn-requestid`.
pub fn error_line(status: u16, op: &str, body: &str, request_id: Option<&str>) -> String {
    let why = parse_error(body).unwrap_or_else(|| body.lines().next().unwrap_or("").to_string());
    match request_id.filter(|i| !i.trim().is_empty()) {
        Some(id) => format!("dynamodb {status} {op}: {why} (request id {id})"),
        None => format!("dynamodb {status} {op}: {why}"),
    }
}

/// An attribute value in DynamoDB JSON as plain JSON: `S` -> string,
/// `N` -> number (string if it doesn't fit), `B` -> `"b64:..."`, sets
/// -> arrays, `M` / `L` recursively, `NULL` -> null.
pub fn plain(av: &Value) -> Value {
    let Some(obj) = av.as_object() else {
        return av.clone();
    };
    let Some((ty, v)) = obj.iter().next() else {
        return Value::Null;
    };
    let num = |s: &str| {
        s.parse::<i64>()
            .map(Value::from)
            .or_else(|_| s.parse::<f64>().map(|f| json!(f)))
            .unwrap_or_else(|_| Value::String(s.into()))
    };
    match ty.as_str() {
        "S" => v.clone(),
        "N" => num(v.as_str().unwrap_or_default()),
        "B" => Value::String(format!("b64:{}", v.as_str().unwrap_or_default())),
        "BOOL" => v.clone(),
        "NULL" => Value::Null,
        "SS" => v.clone(),
        "NS" => Value::Array(
            v.as_array()
                .map(|a| {
                    a.iter()
                        .map(|n| num(n.as_str().unwrap_or_default()))
                        .collect()
                })
                .unwrap_or_default(),
        ),
        "BS" => Value::Array(
            v.as_array()
                .map(|a| {
                    a.iter()
                        .map(|b| Value::String(format!("b64:{}", b.as_str().unwrap_or_default())))
                        .collect()
                })
                .unwrap_or_default(),
        ),
        "L" => Value::Array(
            v.as_array()
                .map(|a| a.iter().map(plain).collect())
                .unwrap_or_default(),
        ),
        "M" => plain_item(v),
        _ => av.clone(),
    }
}

/// A whole item (`{attr: av}`) as plain JSON.
pub fn plain_item(item: &Value) -> Value {
    let mut out = Map::new();
    if let Some(obj) = item.as_object() {
        for (k, v) in obj {
            out.insert(k.clone(), plain(v));
        }
    }
    Value::Object(out)
}

/// The key attributes of `item` (DynamoDB JSON), per `keys`.
pub fn key_of(item: &Value, keys: &[(String, String)]) -> Value {
    let mut out = Map::new();
    for (k, _) in keys {
        if let Some(v) = item.get(k) {
            out.insert(k.clone(), v.clone());
        }
    }
    Value::Object(out)
}

/// One line for the item list: the key attributes first, then the rest.
pub fn summary(item: &Value, keys: &[(String, String)]) -> String {
    let p = plain_item(item);
    let Some(obj) = p.as_object() else {
        return String::new();
    };
    let mut parts = Vec::new();
    for (k, _) in keys {
        if let Some(v) = obj.get(k) {
            parts.push(format!("{k}={}", compact(v)));
        }
    }
    for (k, v) in obj {
        if !keys.iter().any(|(kk, _)| kk == k) {
            parts.push(format!("{k}={}", compact(v)));
        }
    }
    parts.join("  ")
}

fn compact(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// The request for `op` with `body` at `a`'s endpoint.
pub fn request(a: &Access, op: &str, body: &Value) -> CloudResult<AwsRequest> {
    let (scheme, host, path) = match a.env.get("DYNAMODB_ENDPOINT") {
        Some(ep) => split_endpoint(ep)?,
        None => {
            let region = a.region_for("dynamodb");
            if region.is_empty() {
                return Err("set AWS_REGION in the profile".into());
            }
            (
                "https".into(),
                format!("dynamodb.{region}.amazonaws.com"),
                String::new(),
            )
        }
    };
    Ok(AwsRequest {
        method: "POST",
        scheme,
        host,
        path: if path.is_empty() { "/".into() } else { path },
        query: Vec::new(),
        headers: vec![
            ("content-type".into(), "application/x-amz-json-1.0".into()),
            ("x-amz-target".into(), format!("DynamoDB_20120810.{op}")),
        ],
        body: body.to_string().into_bytes(),
        service: "dynamodb",
    })
}

const BODY_LIMIT: usize = 32 * 1024 * 1024;

/// The real client.
#[derive(Default)]
pub struct RealDynamo;

async fn call(a: &Access, op: &str, body: Value) -> CloudResult<String> {
    let creds = a.creds()?;
    let r = request(a, op, &body)?;
    let (status, headers, bytes) = r.send(creds, a.region_for("dynamodb"), BODY_LIMIT).await?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if !(200..300).contains(&status) {
        let id = headers
            .get("x-amzn-requestid")
            .and_then(|v| v.to_str().ok());
        return Err(error_line(status, op, &text, id));
    }
    Ok(text)
}

fn with_start(mut body: Value, start: Option<&Value>) -> Value {
    if let Some(s) = start {
        body["ExclusiveStartKey"] = s.clone();
    }
    body
}

impl TableStore for RealDynamo {
    fn list_tables<'a>(
        &'a self,
        a: &'a Access,
        start: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<TablesPage>> {
        Box::pin(async move {
            let mut body = json!({ "Limit": 100 });
            if let Some(s) = start {
                body["ExclusiveStartTableName"] = json!(s);
            }
            parse_tables(&call(a, "ListTables", body).await?)
        })
    }

    fn describe<'a>(&'a self, a: &'a Access, table: &'a str) -> BoxFut<'a, CloudResult<TableDesc>> {
        Box::pin(async move {
            parse_describe(&call(a, "DescribeTable", json!({ "TableName": table })).await?)
        })
    }

    fn scan<'a>(
        &'a self,
        a: &'a Access,
        table: &'a str,
        limit: u32,
        start: Option<&'a Value>,
    ) -> BoxFut<'a, CloudResult<ItemsPage>> {
        Box::pin(async move {
            let body = with_start(json!({ "TableName": table, "Limit": limit }), start);
            parse_items(&call(a, "Scan", body).await?)
        })
    }

    fn query<'a>(
        &'a self,
        a: &'a Access,
        table: &'a str,
        q: &'a QuerySpec,
        limit: u32,
        start: Option<&'a Value>,
    ) -> BoxFut<'a, CloudResult<ItemsPage>> {
        Box::pin(async move {
            let mut body = json!({
                "TableName": table,
                "Limit": limit,
                "KeyConditionExpression": q.key_condition,
                "ExpressionAttributeValues": q.values,
            });
            if let Some(i) = &q.index {
                body["IndexName"] = json!(i);
            }
            parse_items(&call(a, "Query", with_start(body, start)).await?)
        })
    }

    fn get_item<'a>(
        &'a self,
        a: &'a Access,
        table: &'a str,
        key: &'a Value,
    ) -> BoxFut<'a, CloudResult<Option<Value>>> {
        Box::pin(async move {
            let v = parse(&call(a, "GetItem", json!({ "TableName": table, "Key": key })).await?)?;
            Ok(v.get("Item").cloned())
        })
    }

    fn put_item<'a>(
        &'a self,
        a: &'a Access,
        table: &'a str,
        item: &'a Value,
    ) -> BoxFut<'a, CloudResult<()>> {
        Box::pin(async move {
            call(a, "PutItem", json!({ "TableName": table, "Item": item }))
                .await
                .map(|_| ())
        })
    }

    fn delete_item<'a>(
        &'a self,
        a: &'a Access,
        table: &'a str,
        key: &'a Value,
    ) -> BoxFut<'a, CloudResult<()>> {
        Box::pin(async move {
            call(a, "DeleteItem", json!({ "TableName": table, "Key": key }))
                .await
                .map(|_| ())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::CloudEnv;

    const SCAN: &str = r#"{
      "Count": 2, "ScannedCount": 5,
      "Items": [
        {"pk": {"S": "user#1"}, "sk": {"S": "profile"}, "age": {"N": "41"},
         "tags": {"SS": ["a", "b"]}, "meta": {"M": {"ok": {"BOOL": true}, "n": {"NULL": true}}}},
        {"pk": {"S": "user#2"}, "sk": {"S": "profile"}, "score": {"N": "1.5"},
         "list": {"L": [{"N": "1"}, {"S": "x"}]}, "blob": {"B": "AAE="}}
      ],
      "LastEvaluatedKey": {"pk": {"S": "user#2"}, "sk": {"S": "profile"}}
    }"#;

    /// Plan test 4 (DynamoDB half): a scan page parses with its items,
    /// counts and pagination key; the last page has none.
    #[test]
    fn scan_fixture_parses_with_pagination() {
        let p = parse_items(SCAN).unwrap();
        assert_eq!((p.count, p.scanned, p.items.len()), (2, 5, 2));
        assert_eq!(
            p.next,
            Some(json!({"pk": {"S": "user#2"}, "sk": {"S": "profile"}}))
        );
        let last = parse_items(r#"{"Count":0,"ScannedCount":0,"Items":[]}"#).unwrap();
        assert_eq!(last.next, None);

        let keys = vec![
            ("pk".to_string(), "HASH".to_string()),
            ("sk".to_string(), "RANGE".to_string()),
        ];
        assert_eq!(
            plain_item(&p.items[0]),
            json!({"pk": "user#1", "sk": "profile", "age": 41, "tags": ["a", "b"],
                   "meta": {"ok": true, "n": null}})
        );
        assert_eq!(
            plain_item(&p.items[1]),
            json!({"pk": "user#2", "sk": "profile", "score": 1.5, "list": [1, "x"], "blob": "b64:AAE="})
        );
        assert_eq!(
            key_of(&p.items[0], &keys),
            json!({"pk": {"S": "user#1"}, "sk": {"S": "profile"}})
        );
        let s = summary(&p.items[0], &keys);
        assert!(s.starts_with("pk=user#1  sk=profile  "), "{s}");

        let t =
            parse_tables(r#"{"TableNames":["orders","users"],"LastEvaluatedTableName":"users"}"#)
                .unwrap();
        assert_eq!(t.names, vec!["orders", "users"]);
        assert_eq!(t.next.as_deref(), Some("users"));
        assert_eq!(parse_tables(r#"{"TableNames":[]}"#).unwrap().next, None);

        let d = parse_describe(
            r#"{"Table":{"TableName":"users","TableStatus":"ACTIVE","ItemCount":7,
               "KeySchema":[{"AttributeName":"pk","KeyType":"HASH"},{"AttributeName":"sk","KeyType":"RANGE"}]}}"#,
        )
        .unwrap();
        assert_eq!(d.keys, keys);
        assert_eq!(d.item_count, Some(7));
        assert_eq!(
            parse_error(r#"{"__type":"com.amazonaws.dynamodb.v20120810#ResourceNotFoundException","message":"no table"}"#)
                .as_deref(),
            Some("ResourceNotFoundException: no table")
        );
        let denied = r#"{"__type":"com.amazon.coral.service#AccessDeniedException","Message":"not authorized to perform: dynamodb:Scan"}"#;
        assert_eq!(
            error_line(400, "Scan", denied, Some("RID7")),
            "dynamodb 400 Scan: AccessDeniedException: not authorized to perform: dynamodb:Scan (request id RID7)"
        );
        assert_eq!(
            error_line(500, "Scan", "oops", None),
            "dynamodb 500 Scan: oops"
        );
    }

    #[test]
    fn requests_carry_the_target() {
        let a = Access {
            env: CloudEnv::new(
                "dev",
                vec![("AWS_REGION".into(), "us-east-2".into())],
                vec![],
            ),
            creds: None,
        };
        let r = request(&a, "Scan", &json!({"TableName": "t"})).unwrap();
        assert_eq!(r.url(), "https://dynamodb.us-east-2.amazonaws.com/");
        assert!(
            r.headers
                .contains(&("x-amz-target".into(), "DynamoDB_20120810.Scan".into()))
        );
        let local = Access {
            env: CloudEnv::new(
                "dev",
                vec![("DYNAMODB_ENDPOINT".into(), "http://localhost:8000".into())],
                vec![],
            ),
            creds: None,
        };
        assert_eq!(
            request(&local, "Scan", &json!({})).unwrap().url(),
            "http://localhost:8000/"
        );
    }
}
