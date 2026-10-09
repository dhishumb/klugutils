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
use crate::filter_expr::{Compiled, Cond};

/// One page of `ListTables`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TablesPage {
    pub names: Vec<String>,
    /// `LastEvaluatedTableName`: start the next page here.
    pub next: Option<String>,
}

/// What `DescribeTable` says, trimmed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableDesc {
    pub name: String,
    pub status: String,
    pub item_count: Option<u64>,
    /// `(attribute, HASH | RANGE)`, in key-schema order.
    pub keys: Vec<(String, String)>,
    /// The global and local secondary indexes.
    pub indexes: Vec<IndexDef>,
    /// `AttributeDefinitions`: `(attribute, S | N | B)` of every key
    /// attribute (the table's and the indexes').
    pub attr_types: Vec<(String, String)>,
    /// The whole `Table` object, for the detail pane.
    pub raw: Value,
}

impl TableDesc {
    /// The key schema of `index` (`None` = the table's own).
    pub fn keys_of(&self, index: Option<&str>) -> Option<&[(String, String)]> {
        match index {
            None => Some(&self.keys),
            Some(i) => self
                .indexes
                .iter()
                .find(|x| x.name == i)
                .map(|x| x.keys.as_slice()),
        }
    }

    /// The declared type (`S` / `N` / `B`) of key attribute `attr`.
    pub fn attr_type(&self, attr: &str) -> Option<&str> {
        self.attr_types
            .iter()
            .find(|(a, _)| a == attr)
            .map(|(_, t)| t.as_str())
    }
}

/// A secondary index from `DescribeTable`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IndexDef {
    pub name: String,
    /// Global (`true`) or local.
    pub global: bool,
    /// `(attribute, HASH | RANGE)`.
    pub keys: Vec<(String, String)>,
}

/// Where the middle pane's items come from: a scan (with a filter
/// expression, or none) or a query.
#[derive(Clone, Debug, PartialEq)]
pub enum ItemSource {
    Scan(Option<Box<Compiled>>),
    Query(Box<QuerySpec>),
}

impl Default for ItemSource {
    fn default() -> Self {
        ItemSource::Scan(None)
    }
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

/// A `Query`: the key condition (and an optional filter) with the
/// placeholders both use, the index, the order and the page size.
#[derive(Clone, Debug, PartialEq)]
pub struct QuerySpec {
    /// `#k0 = :k0 AND begins_with(#k1, :k1)`.
    pub key_condition: String,
    /// `FilterExpression` (`#n..` / `:v..` placeholders), if any.
    pub filter: Option<String>,
    /// `ExpressionAttributeNames` of both expressions.
    pub names: Map<String, Value>,
    /// `ExpressionAttributeValues` of both: `{":k0": {"S": "a"}}`.
    pub values: Map<String, Value>,
    pub index: Option<String>,
    /// `ScanIndexForward` (`false`: descending).
    pub forward: bool,
    pub consistent: bool,
    /// `Limit`: items evaluated per request (one page).
    pub limit: u32,
    /// The parsed key condition and filter (the mocks evaluate them).
    pub key_cond: Cond,
    pub filter_cond: Option<Cond>,
    /// What the pane footer says: `pk = "user#1" AND sk begins_with "o"`.
    pub summary: String,
    /// `ProjectionExpression` (`#p..` placeholders, in `names`): only
    /// these attributes come back. `None` = the whole item.
    pub projection: Option<String>,
}

/// The `Scan` request body: `filter` as `FilterExpression`.
pub fn scan_body(
    table: &str,
    filter: Option<&Compiled>,
    limit: u32,
    start: Option<&Value>,
) -> Value {
    let mut body = json!({ "TableName": table, "Limit": limit });
    if let Some(f) = filter {
        body["FilterExpression"] = json!(f.expression);
        body["ExpressionAttributeNames"] = Value::Object(f.names.clone());
        if !f.values.is_empty() {
            body["ExpressionAttributeValues"] = Value::Object(f.values.clone());
        }
    }
    with_start(body, start)
}

/// The `Query` request body.
pub fn query_body(table: &str, q: &QuerySpec, limit: u32, start: Option<&Value>) -> Value {
    let mut body = json!({
        "TableName": table,
        "Limit": limit,
        "KeyConditionExpression": q.key_condition,
        "ExpressionAttributeNames": q.names,
        "ExpressionAttributeValues": q.values,
        "ScanIndexForward": q.forward,
    });
    if let Some(i) = &q.index {
        body["IndexName"] = json!(i);
    }
    if let Some(f) = &q.filter {
        body["FilterExpression"] = json!(f);
    }
    if q.consistent {
        body["ConsistentRead"] = json!(true);
    }
    if let Some(p) = &q.projection {
        body["ProjectionExpression"] = json!(p);
    }
    with_start(body, start)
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
    /// `Scan`, `limit` items from `start` (through `filter`).
    fn scan<'a>(
        &'a self,
        a: &'a Access,
        table: &'a str,
        filter: Option<&'a Compiled>,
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
    Ok(describe_table(t))
}

fn key_schema(v: &Value) -> Vec<(String, String)> {
    v.as_array()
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
        .unwrap_or_default()
}

/// A [`TableDesc`] from a `Table` object (`DescribeTable`'s, or a
/// fixture's): keys, indexes, attribute types.
pub fn describe_table(t: &Value) -> TableDesc {
    let mut indexes = Vec::new();
    for (field, global) in [
        ("GlobalSecondaryIndexes", true),
        ("LocalSecondaryIndexes", false),
    ] {
        for i in t[field].as_array().into_iter().flatten() {
            indexes.push(IndexDef {
                name: i["IndexName"].as_str().unwrap_or_default().to_string(),
                global,
                keys: key_schema(&i["KeySchema"]),
            });
        }
    }
    TableDesc {
        name: t["TableName"].as_str().unwrap_or_default().to_string(),
        status: t["TableStatus"].as_str().unwrap_or_default().to_string(),
        item_count: t["ItemCount"].as_u64(),
        keys: key_schema(&t["KeySchema"]),
        indexes,
        attr_types: t["AttributeDefinitions"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|d| {
                        (
                            d["AttributeName"].as_str().unwrap_or_default().to_string(),
                            d["AttributeType"].as_str().unwrap_or_default().to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default(),
        raw: t.clone(),
    }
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
        filter: Option<&'a Compiled>,
        limit: u32,
        start: Option<&'a Value>,
    ) -> BoxFut<'a, CloudResult<ItemsPage>> {
        Box::pin(async move {
            let body = scan_body(table, filter, limit, start);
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
            let body = query_body(table, q, limit, start);
            parse_items(&call(a, "Query", body).await?)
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
