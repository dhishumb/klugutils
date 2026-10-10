//! In-memory backends for tests and the glyph guard. Not `cfg(test)`:
//! `kludge-core`'s screen tests install them through
//! [`crate::CloudTab::install_for_tests`]. Each records the calls it
//! gets (`calls`), so a test can prove a refused write never ran.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::Backends;
use crate::auth::{BoxFut, CloudEnv};
use crate::aws::{Access, CloudResult};
use crate::dynamo::{self, ItemsPage, QuerySpec, TableDesc, TableStore, TablesPage};
use crate::elasticache::{self, AwsCache, CacheUser, ElastiCache, Page};
use crate::filter_expr::{self, Compiled};
use crate::hub::AwsLists;
use crate::s3::{Bucket, ListPage, ObjectMeta, ObjectStore, S3Object};
use crate::valkey::{KvBrowser, Pairs, ScanPage, Scored, StreamEntry, glob};
use crate::vault::VaultHub;

/// The fake Vault on loopback (the Vault view's tests, the glyph guard).
pub mod vault;
pub use vault::{
    FakeVault, VAULT_ROLE, VAULT_ROLE_ARN, VAULT_SECRET, VaultReq, VaultState, vault_env,
    vault_fake,
};

/// The mock Lambda + CloudWatch Logs (the Lambda view's tests, the glyph
/// guard).
pub mod lambda;
pub use lambda::{
    LAMBDA_FN, LAMBDA_IMAGE_FN, LAMBDA_QUIET_FN, LAMBDA_SECRET, MockLambda, lambda_config,
    lambda_env,
};

fn log<T>(calls: &Mutex<Vec<T>>, s: T) {
    calls.lock().unwrap_or_else(|e| e.into_inner()).push(s);
}

/// A Valkey value.
#[derive(Clone, Debug)]
pub enum MockValue {
    Str(String),
    Hash(Vec<(String, String)>),
    List(Vec<String>),
    Set(Vec<String>),
    Zset(Vec<(String, f64)>),
    /// Entries oldest first: `(id, [(field, value)])`.
    Stream(Vec<(String, Vec<(String, String)>)>),
}

impl MockValue {
    fn kind(&self) -> &'static str {
        match self {
            MockValue::Str(_) => "string",
            MockValue::Hash(_) => "hash",
            MockValue::List(_) => "list",
            MockValue::Set(_) => "set",
            MockValue::Zset(_) => "zset",
            MockValue::Stream(_) => "stream",
        }
    }

    fn len(&self) -> usize {
        match self {
            MockValue::Str(s) => s.len(),
            MockValue::Hash(h) => h.len(),
            MockValue::List(l) | MockValue::Set(l) => l.len(),
            MockValue::Zset(z) => z.len(),
            MockValue::Stream(s) => s.len(),
        }
    }
}

/// `LRANGE` / `ZRANGE` indexes over `n` elements: `start..=stop`, a
/// negative one from the end, clamped.
fn range(n: usize, start: i64, stop: i64) -> std::ops::Range<usize> {
    let at = |i: i64| {
        if i < 0 {
            (n as i64 + i).max(0) as usize
        } else {
            (i as usize).min(n)
        }
    };
    let (s, e) = (at(start), at(stop).saturating_add(1).min(n));
    s..e.max(s)
}

/// A keyspace; `SCAN`'s cursor is an index into the sorted keys.
#[derive(Default)]
pub struct MockKv {
    pub keys: BTreeMap<String, (MockValue, i64)>,
    pub calls: Mutex<Vec<String>>,
    /// Every `GET` waits this long first (a slow server, for cancels).
    pub get_delay: Option<std::time::Duration>,
    /// Per `SCAN` / `PING`: the target it was asked for and whether AWS
    /// credentials came along - `<label> creds` / `<label> nocreds` (the
    /// connection tests read it).
    pub targets: Mutex<Vec<String>>,
}

impl MockKv {
    fn note_target(&self, a: &Access) {
        let label = match crate::valkey::target_from_env(&a.env) {
            Ok(t) => t.label(),
            Err(e) => format!("error: {e}"),
        };
        let creds = if a.creds.is_some() {
            "creds"
        } else {
            "nocreds"
        };
        log(&self.targets, format!("{label} {creds}"));
    }
}

impl MockKv {
    /// A few keys of every type.
    pub fn sample() -> Self {
        let mut keys = BTreeMap::new();
        keys.insert(
            "user:1".into(),
            (
                MockValue::Str("{\"name\":\"Ada\",\"lang\":\"en\"}".into()),
                -1,
            ),
        );
        keys.insert(
            "user:2".into(),
            (MockValue::Str("plain text value".into()), 3600),
        );
        keys.insert(
            "profile:1".into(),
            (
                MockValue::Hash(vec![
                    ("name".into(), "Ada".into()),
                    ("role".into(), "admin".into()),
                ]),
                -1,
            ),
        );
        keys.insert(
            "queue:jobs".into(),
            (MockValue::List(vec!["job-1".into(), "job-2".into()]), -1),
        );
        keys.insert(
            "tags".into(),
            (MockValue::Set(vec!["b".into(), "a".into()]), -1),
        );
        keys.insert(
            "leaderboard".into(),
            (
                MockValue::Zset(vec![("ada".into(), 42.0), ("bob".into(), 7.5)]),
                90,
            ),
        );
        Self {
            keys,
            calls: Mutex::new(Vec::new()),
            get_delay: None,
            targets: Mutex::new(Vec::new()),
        }
    }

    /// [`MockKv::sample`] plus one key per shape the typed detail pages:
    /// `events` (a stream of 3), `big:list` / `big:set` / `big:zset`
    /// (450 elements each) and `big:hash` (a JSON value, a long one).
    pub fn typed() -> Self {
        let mut kv = Self::sample();
        let n = 450;
        kv.keys.insert(
            "events".into(),
            (
                MockValue::Stream(
                    (0..3)
                        .map(|i| {
                            (
                                format!("170000000000{i}-0"),
                                vec![
                                    ("type".into(), ["login", "view", "logout"][i].into()),
                                    ("user".into(), "ada".into()),
                                ],
                            )
                        })
                        .collect(),
                ),
                -1,
            ),
        );
        kv.keys.insert(
            "big:list".into(),
            (
                MockValue::List((0..n).map(|i| format!("job-{i:03}")).collect()),
                -1,
            ),
        );
        kv.keys.insert(
            "big:set".into(),
            (
                MockValue::Set((0..n).map(|i| format!("m{i:03}")).collect()),
                -1,
            ),
        );
        kv.keys.insert(
            "big:zset".into(),
            (
                MockValue::Zset((0..n).map(|i| (format!("p{i:03}"), i as f64)).collect()),
                600,
            ),
        );
        kv.keys.insert(
            "big:hash".into(),
            (
                MockValue::Hash(vec![
                    ("name".into(), "Ada".into()),
                    ("prefs".into(), r#"{"theme":"dark","size":12}"#.into()),
                    ("note".into(), "x".repeat(200)),
                ]),
                -1,
            ),
        );
        kv
    }

    /// `n` string keys `key:00000` ..
    pub fn with_n_keys(n: usize) -> Self {
        let keys = (0..n)
            .map(|i| {
                (
                    format!("key:{i:05}"),
                    (MockValue::Str(format!("value {i}")), -1),
                )
            })
            .collect();
        Self {
            keys,
            calls: Mutex::new(Vec::new()),
            get_delay: None,
            targets: Mutex::new(Vec::new()),
        }
    }

    fn val(&self, key: &str) -> Option<&MockValue> {
        self.keys.get(key).map(|(v, _)| v)
    }
}

fn ready<'a, T: Send + 'a>(v: T) -> BoxFut<'a, T> {
    Box::pin(async move { v })
}

impl KvBrowser for MockKv {
    fn scan<'a>(
        &'a self,
        _a: &'a Access,
        cursor: u64,
        pattern: &'a str,
        count: u32,
    ) -> BoxFut<'a, CloudResult<ScanPage>> {
        log(&self.calls, format!("SCAN {cursor} {pattern}"));
        self.note_target(_a);
        let from = cursor as usize;
        let n = count.max(1) as usize;
        let keys = self
            .keys
            .keys()
            .skip(from)
            .take(n)
            .filter(|k| glob(pattern, k))
            .cloned()
            .collect();
        let next = if from + n >= self.keys.len() {
            0
        } else {
            (from + n) as u64
        };
        ready(Ok(ScanPage { cursor: next, keys }))
    }

    fn key_type<'a>(&'a self, _a: &'a Access, key: &'a str) -> BoxFut<'a, CloudResult<String>> {
        log(&self.calls, format!("TYPE {key}"));
        let t = self.val(key).map_or("none", MockValue::kind);
        ready(Ok(t.into()))
    }

    fn ttl<'a>(&'a self, _a: &'a Access, key: &'a str) -> BoxFut<'a, CloudResult<i64>> {
        ready(Ok(self.keys.get(key).map_or(-2, |(_, t)| *t)))
    }

    fn get<'a>(&'a self, _a: &'a Access, key: &'a str) -> BoxFut<'a, CloudResult<Option<Vec<u8>>>> {
        let v = match self.val(key) {
            Some(MockValue::Str(s)) => Ok(Some(s.clone().into_bytes())),
            None => Ok(None),
            _ => Err("valkey: WRONGTYPE".into()),
        };
        match self.get_delay {
            Some(d) => Box::pin(async move {
                tokio::time::sleep(d).await;
                v
            }),
            None => ready(v),
        }
    }

    fn hgetall<'a>(&'a self, _a: &'a Access, key: &'a str) -> BoxFut<'a, CloudResult<Pairs>> {
        log(&self.calls, format!("HGETALL {key}"));
        let v = match self.val(key) {
            Some(MockValue::Hash(h)) => h
                .iter()
                .map(|(f, v)| (f.clone().into_bytes(), v.clone().into_bytes()))
                .collect(),
            _ => Vec::new(),
        };
        ready(Ok(v))
    }

    fn hget<'a>(
        &'a self,
        _a: &'a Access,
        key: &'a str,
        field: &'a str,
    ) -> BoxFut<'a, CloudResult<Option<Vec<u8>>>> {
        log(&self.calls, format!("HGET {key} {field}"));
        let v = match self.val(key) {
            Some(MockValue::Hash(h)) => h
                .iter()
                .find(|(f, _)| f == field)
                .map(|(_, v)| v.clone().into_bytes()),
            _ => None,
        };
        ready(Ok(v))
    }

    fn lrange<'a>(
        &'a self,
        _a: &'a Access,
        key: &'a str,
        start: i64,
        stop: i64,
    ) -> BoxFut<'a, CloudResult<Vec<Vec<u8>>>> {
        log(&self.calls, format!("LRANGE {key} {start} {stop}"));
        let v = match self.val(key) {
            Some(MockValue::List(l)) => l[range(l.len(), start, stop)]
                .iter()
                .map(|s| s.clone().into_bytes())
                .collect(),
            _ => Vec::new(),
        };
        ready(Ok(v))
    }

    fn smembers<'a>(
        &'a self,
        _a: &'a Access,
        key: &'a str,
    ) -> BoxFut<'a, CloudResult<Vec<Vec<u8>>>> {
        let v = match self.val(key) {
            Some(MockValue::Set(l)) => l.iter().map(|s| s.clone().into_bytes()).collect(),
            _ => Vec::new(),
        };
        ready(Ok(v))
    }

    fn zrange<'a>(
        &'a self,
        _a: &'a Access,
        key: &'a str,
        start: i64,
        stop: i64,
    ) -> BoxFut<'a, CloudResult<Scored>> {
        log(&self.calls, format!("ZRANGE {key} {start} {stop}"));
        let v = match self.val(key) {
            Some(MockValue::Zset(z)) => z[range(z.len(), start, stop)]
                .iter()
                .map(|(m, s)| (m.clone().into_bytes(), s.to_string()))
                .collect(),
            _ => Vec::new(),
        };
        ready(Ok(v))
    }

    fn object_encoding<'a>(
        &'a self,
        _a: &'a Access,
        key: &'a str,
    ) -> BoxFut<'a, CloudResult<String>> {
        let e = match self.val(key) {
            Some(MockValue::Str(s)) if s.parse::<i64>().is_ok() => "int",
            Some(MockValue::Str(_)) => "embstr",
            Some(MockValue::Stream(_)) => "stream",
            Some(v) if v.len() > 128 => "hashtable",
            Some(_) => "listpack",
            None => return ready(Err("valkey: ERR no such key".into())),
        };
        ready(Ok(e.into()))
    }

    fn memory_usage<'a>(&'a self, _a: &'a Access, key: &'a str) -> BoxFut<'a, CloudResult<i64>> {
        ready(
            self.val(key)
                .map(|v| 56 + 16 * v.len() as i64)
                .ok_or_else(|| "valkey: no such key".to_string()),
        )
    }

    fn len<'a>(
        &'a self,
        _a: &'a Access,
        key: &'a str,
        _kind: &'a str,
    ) -> BoxFut<'a, CloudResult<i64>> {
        ready(Ok(self.val(key).map_or(0, |v| v.len() as i64)))
    }

    fn sscan<'a>(
        &'a self,
        _a: &'a Access,
        key: &'a str,
        cursor: u64,
        count: u32,
    ) -> BoxFut<'a, CloudResult<(u64, Vec<Vec<u8>>)>> {
        log(&self.calls, format!("SSCAN {key} {cursor}"));
        let v = match self.val(key) {
            Some(MockValue::Set(l)) => {
                let from = cursor as usize;
                let to = (from + count.max(1) as usize).min(l.len());
                let next = if to >= l.len() { 0 } else { to as u64 };
                (
                    next,
                    l[from.min(to)..to]
                        .iter()
                        .map(|s| s.clone().into_bytes())
                        .collect(),
                )
            }
            _ => (0, Vec::new()),
        };
        ready(Ok(v))
    }

    fn xrevrange<'a>(
        &'a self,
        _a: &'a Access,
        key: &'a str,
        count: u32,
    ) -> BoxFut<'a, CloudResult<Vec<StreamEntry>>> {
        let v = match self.val(key) {
            Some(MockValue::Stream(s)) => s
                .iter()
                .rev()
                .take(count as usize)
                .map(|(id, fv)| {
                    (
                        id.clone(),
                        fv.iter()
                            .map(|(f, v)| (f.clone().into_bytes(), v.clone().into_bytes()))
                            .collect(),
                    )
                })
                .collect(),
            _ => Vec::new(),
        };
        ready(Ok(v))
    }

    fn info<'a>(&'a self, _a: &'a Access) -> BoxFut<'a, CloudResult<String>> {
        ready(Ok("# Server\r\nvalkey_version:8.0.0\r\n".into()))
    }

    fn ping<'a>(&'a self, _a: &'a Access) -> BoxFut<'a, CloudResult<String>> {
        log(&self.calls, "PING".into());
        self.note_target(_a);
        ready(Ok("PONG".into()))
    }
}

/// Buckets of objects; list pages of `page` entries.
pub struct MockS3 {
    pub buckets: Vec<Bucket>,
    pub objects: Mutex<BTreeMap<(String, String), Vec<u8>>>,
    pub page: usize,
    pub calls: Mutex<Vec<String>>,
}

impl MockS3 {
    /// Two buckets; `logs` has folders and a JSON object.
    pub fn sample() -> Self {
        let mut o = BTreeMap::new();
        let put = |o: &mut BTreeMap<(String, String), Vec<u8>>, b: &str, k: &str, v: &str| {
            o.insert((b.to_string(), k.to_string()), v.as_bytes().to_vec());
        };
        put(&mut o, "logs", "2024/01/app.log", "line one\nline two\n");
        put(&mut o, "logs", "2024/02/app.log", "feb\n");
        put(
            &mut o,
            "logs",
            "config.json",
            "{\"level\":\"info\",\"retain_days\":30}",
        );
        put(&mut o, "logs", "readme.txt", "hello");
        put(&mut o, "assets", "logo.svg", "<svg/>");
        Self {
            buckets: vec![
                Bucket {
                    name: "assets".into(),
                    created: "2023-05-06T07:08:09.000Z".into(),
                },
                Bucket {
                    name: "logs".into(),
                    created: "2024-01-02T03:04:05.000Z".into(),
                },
            ],
            objects: Mutex::new(o),
            page: 1000,
            calls: Mutex::new(Vec::new()),
        }
    }
}

impl ObjectStore for MockS3 {
    fn list_buckets<'a>(&'a self, _a: &'a Access) -> BoxFut<'a, CloudResult<Vec<Bucket>>> {
        log(&self.calls, "ListBuckets".into());
        ready(Ok(self.buckets.clone()))
    }

    fn list<'a>(
        &'a self,
        _a: &'a Access,
        bucket: &'a str,
        prefix: &'a str,
        delimiter: Option<&'a str>,
        token: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<ListPage>> {
        log(&self.calls, format!("List {bucket} {prefix}"));
        let objs = self.objects.lock().unwrap_or_else(|e| e.into_inner());
        // Entries in key order: a prefix once, where it first appears.
        let mut entries: Vec<Result<String, S3Object>> = Vec::new();
        for ((b, k), v) in objs.iter() {
            if b != bucket || !k.starts_with(prefix) {
                continue;
            }
            let rest = &k[prefix.len()..];
            match delimiter.and_then(|d| rest.find(d).map(|i| (i, d.len()))) {
                Some((i, dl)) => {
                    let p = format!("{prefix}{}", &rest[..i + dl]);
                    if !entries.iter().any(|e| e.as_ref().is_ok_and(|x| *x == p)) {
                        entries.push(Ok(p));
                    }
                }
                None => entries.push(Err(S3Object {
                    key: k.clone(),
                    size: v.len() as u64,
                    modified: "2024-02-01T00:00:00.000Z".into(),
                    etag: "e".into(),
                })),
            }
        }
        let from: usize = token.and_then(|t| t.parse().ok()).unwrap_or(0);
        let mut page = ListPage::default();
        for e in entries.iter().skip(from).take(self.page) {
            match e {
                Ok(p) => page.prefixes.push(p.clone()),
                Err(o) => page.objects.push(o.clone()),
            }
        }
        if from + self.page < entries.len() {
            page.next = Some((from + self.page).to_string());
        }
        ready(Ok(page))
    }

    fn head<'a>(
        &'a self,
        _a: &'a Access,
        bucket: &'a str,
        key: &'a str,
    ) -> BoxFut<'a, CloudResult<ObjectMeta>> {
        let objs = self.objects.lock().unwrap_or_else(|e| e.into_inner());
        let r = objs
            .get(&(bucket.to_string(), key.to_string()))
            .map(|v| ObjectMeta {
                size: v.len() as u64,
                content_type: Some(
                    if key.ends_with(".json") {
                        "application/json"
                    } else {
                        "text/plain"
                    }
                    .into(),
                ),
                modified: Some("Thu, 01 Feb 2024 00:00:00 GMT".into()),
                etag: Some("e".into()),
            })
            .ok_or_else(|| "s3 404 HEAD: NoSuchKey".to_string());
        ready(r)
    }

    fn get_range<'a>(
        &'a self,
        _a: &'a Access,
        bucket: &'a str,
        key: &'a str,
        start: u64,
        len: u64,
    ) -> BoxFut<'a, CloudResult<Vec<u8>>> {
        let objs = self.objects.lock().unwrap_or_else(|e| e.into_inner());
        let r = objs
            .get(&(bucket.to_string(), key.to_string()))
            .map(|v| {
                let s = (start as usize).min(v.len());
                let e = (s + len as usize).min(v.len());
                v[s..e].to_vec()
            })
            .ok_or_else(|| "s3 404 GET: NoSuchKey".to_string());
        ready(r)
    }

    fn put<'a>(
        &'a self,
        _a: &'a Access,
        bucket: &'a str,
        key: &'a str,
        body: Vec<u8>,
    ) -> BoxFut<'a, CloudResult<()>> {
        log(&self.calls, format!("Put {bucket} {key} {}", body.len()));
        self.objects
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert((bucket.into(), key.into()), body);
        ready(Ok(()))
    }

    fn delete<'a>(
        &'a self,
        _a: &'a Access,
        bucket: &'a str,
        key: &'a str,
    ) -> BoxFut<'a, CloudResult<()>> {
        log(&self.calls, format!("Delete {bucket} {key}"));
        self.objects
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&(bucket.to_string(), key.to_string()));
        ready(Ok(()))
    }
}

/// Tables of DynamoDB-JSON items; scan pages of `page`. A filtered scan
/// and a query are evaluated (`filter_expr::matches`); every `Scan` /
/// `Query` request body is kept in `bodies`, built as the real client
/// builds it.
pub struct MockDynamo {
    pub tables: BTreeMap<String, (TableDesc, Mutex<Vec<Value>>)>,
    pub page: usize,
    pub calls: Mutex<Vec<String>>,
    pub bodies: Mutex<Vec<Value>>,
}

/// `item` with only the top-level attributes `projection` names
/// (`#p0, #p1` resolved through `names`; plain names as they are).
fn project(item: &Value, projection: &str, names: &serde_json::Map<String, Value>) -> Value {
    let keep: Vec<String> = projection
        .split(',')
        .map(str::trim)
        .map(|p| match names.get(p).and_then(Value::as_str) {
            Some(n) => n.to_string(),
            None => p.to_string(),
        })
        .collect();
    let mut out = serde_json::Map::new();
    if let Some(o) = item.as_object() {
        for (k, v) in o {
            if keep.iter().any(|x| x == k) {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    Value::Object(out)
}

/// The number in a DynamoDB `N`, for sorting.
fn sort_key(item: &Value, attr: &str) -> (f64, String) {
    match item.get(attr) {
        Some(v) => match (v.get("N").and_then(Value::as_str), v.get("S")) {
            (Some(n), _) => (n.parse().unwrap_or(0.0), String::new()),
            (None, Some(s)) => (0.0, s.as_str().unwrap_or_default().to_string()),
            _ => (0.0, String::new()),
        },
        None => (0.0, String::new()),
    }
}

impl MockDynamo {
    /// A table from a `DescribeTable` `Table` object (keys, indexes,
    /// attribute types) holding `items`.
    pub fn add_described(&mut self, table: Value, items: Vec<Value>) {
        let desc = dynamo::describe_table(&table);
        self.tables
            .insert(desc.name.clone(), (desc, Mutex::new(items)));
    }

    /// The `Scan` / `Query` bodies sent so far.
    pub fn bodies(&self) -> Vec<Value> {
        self.bodies
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// `limit` items of `items` from after `start` (by the table key),
    /// evaluated through `keep`: the page, and the key to continue from.
    fn page_of(
        &self,
        d: &TableDesc,
        items: &[Value],
        limit: u32,
        start: Option<&Value>,
        keep: &dyn Fn(&Value) -> bool,
        last_keys: &[(String, String)],
    ) -> ItemsPage {
        let from = start
            .and_then(|s| {
                let want = dynamo::key_of(s, &d.keys);
                items
                    .iter()
                    .position(|i| dynamo::key_of(i, &d.keys) == want)
            })
            .map_or(0, |p| p + 1);
        let n = (limit as usize).min(self.page).max(1);
        let seen: Vec<&Value> = items.iter().skip(from).take(n).collect();
        let next = (from + n < items.len() && !seen.is_empty()).then(|| {
            let last = seen[seen.len() - 1];
            let mut k = dynamo::key_of(last, &d.keys);
            if let (Some(o), Value::Object(extra)) =
                (k.as_object_mut(), dynamo::key_of(last, last_keys))
            {
                o.extend(extra);
            }
            k
        });
        let page: Vec<Value> = seen
            .iter()
            .filter(|i| keep(i))
            .map(|i| (*i).clone())
            .collect();
        ItemsPage {
            count: page.len() as u64,
            scanned: seen.len() as u64,
            items: page,
            next,
        }
    }
    /// A table `name` of `n` items `{"pk": {"S": "item#00000"}, "n": ..}`.
    pub fn add_table(&mut self, name: &str, n: usize) {
        let items = (0..n)
            .map(|i| json!({"pk": {"S": format!("item#{i:05}")}, "n": {"N": i.to_string()}}))
            .collect();
        self.tables.insert(
            name.to_string(),
            (
                TableDesc {
                    name: name.into(),
                    status: "ACTIVE".into(),
                    item_count: Some(n as u64),
                    raw: json!({ "TableName": name, "ItemCount": n }),
                    keys: vec![("pk".into(), "HASH".into())],
                    ..TableDesc::default()
                },
                Mutex::new(items),
            ),
        );
    }

    /// `users` (pk + sk, three items) and `orders` (pk, empty).
    pub fn sample() -> Self {
        let keys = |k: &[(&str, &str)]| {
            k.iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect()
        };
        let desc = |name: &str, k: Vec<(String, String)>, n: u64| TableDesc {
            name: name.into(),
            status: "ACTIVE".into(),
            item_count: Some(n),
            raw: json!({ "TableName": name, "TableStatus": "ACTIVE", "ItemCount": n }),
            keys: k,
            ..TableDesc::default()
        };
        let users = vec![
            json!({"pk": {"S": "user#1"}, "sk": {"S": "profile"}, "name": {"S": "Ada"}, "age": {"N": "36"}}),
            json!({"pk": {"S": "user#2"}, "sk": {"S": "profile"}, "name": {"S": "Bob"}, "tags": {"SS": ["x"]}}),
            json!({"pk": {"S": "user#2"}, "sk": {"S": "order#9"}, "total": {"N": "12.5"}}),
        ];
        let mut tables = BTreeMap::new();
        tables.insert(
            "users".to_string(),
            (
                desc("users", keys(&[("pk", "HASH"), ("sk", "RANGE")]), 3),
                Mutex::new(users),
            ),
        );
        tables.insert(
            "orders".to_string(),
            (
                desc("orders", keys(&[("pk", "HASH")]), 0),
                Mutex::new(Vec::new()),
            ),
        );
        Self {
            tables,
            page: 100,
            calls: Mutex::new(Vec::new()),
            bodies: Mutex::new(Vec::new()),
        }
    }

    fn table(&self, t: &str) -> CloudResult<&(TableDesc, Mutex<Vec<Value>>)> {
        self.tables
            .get(t)
            .ok_or_else(|| format!("dynamodb 400 {t}: ResourceNotFoundException"))
    }
}

impl TableStore for MockDynamo {
    fn list_tables<'a>(
        &'a self,
        _a: &'a Access,
        start: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<TablesPage>> {
        log(&self.calls, "ListTables".into());
        let names = self
            .tables
            .keys()
            .filter(|n| start.is_none_or(|s| n.as_str() > s))
            .cloned()
            .collect();
        ready(Ok(TablesPage { names, next: None }))
    }

    fn describe<'a>(
        &'a self,
        _a: &'a Access,
        table: &'a str,
    ) -> BoxFut<'a, CloudResult<TableDesc>> {
        log(&self.calls, format!("DescribeTable {table}"));
        ready(self.table(table).map(|(d, _)| d.clone()))
    }

    fn scan<'a>(
        &'a self,
        _a: &'a Access,
        table: &'a str,
        filter: Option<&'a Compiled>,
        limit: u32,
        start: Option<&'a Value>,
    ) -> BoxFut<'a, CloudResult<ItemsPage>> {
        match filter {
            Some(f) => log(&self.calls, format!("Scan {table} {}", f.expression)),
            None => log(&self.calls, format!("Scan {table}")),
        }
        log(&self.bodies, dynamo::scan_body(table, filter, limit, start));
        let r = self.table(table).map(|(d, items)| {
            let items = items.lock().unwrap_or_else(|e| e.into_inner());
            let keep = |i: &Value| filter.is_none_or(|f| filter_expr::matches(&f.cond, i));
            self.page_of(d, &items, limit, start, &keep, &[])
        });
        ready(r)
    }

    fn query<'a>(
        &'a self,
        _a: &'a Access,
        table: &'a str,
        q: &'a QuerySpec,
        limit: u32,
        start: Option<&'a Value>,
    ) -> BoxFut<'a, CloudResult<ItemsPage>> {
        log(&self.calls, format!("Query {table} {}", q.key_condition));
        log(&self.bodies, dynamo::query_body(table, q, limit, start));
        let r = self.table(table).and_then(|(d, items)| {
            let keys = d
                .keys_of(q.index.as_deref())
                .ok_or_else(|| {
                    format!(
                        "dynamodb 400 Query: ValidationException: no index {:?}",
                        q.index
                    )
                })?
                .to_vec();
            let items = items.lock().unwrap_or_else(|e| e.into_inner());
            // The partition's items in sort-key order (reversed for desc).
            let mut hits: Vec<Value> = items
                .iter()
                .filter(|i| filter_expr::matches(&q.key_cond, i))
                .cloned()
                .collect();
            if let Some((sk, _)) = keys.iter().find(|(_, t)| t == "RANGE") {
                hits.sort_by(|a, b| {
                    sort_key(a, sk)
                        .partial_cmp(&sort_key(b, sk))
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
            }
            if !q.forward {
                hits.reverse();
            }
            let keep = |i: &Value| {
                q.filter_cond
                    .as_ref()
                    .is_none_or(|c| filter_expr::matches(c, i))
            };
            let mut page = self.page_of(d, &hits, limit, start, &keep, &keys);
            if let Some(p) = &q.projection {
                page.items = page.items.iter().map(|i| project(i, p, &q.names)).collect();
            }
            Ok(page)
        });
        ready(r)
    }

    fn get_item<'a>(
        &'a self,
        _a: &'a Access,
        table: &'a str,
        key: &'a Value,
    ) -> BoxFut<'a, CloudResult<Option<Value>>> {
        log(&self.calls, format!("GetItem {table} {key}"));
        let r = self.table(table).map(|(d, items)| {
            let items = items.lock().unwrap_or_else(|e| e.into_inner());
            items
                .iter()
                .find(|i| dynamo::key_of(i, &d.keys) == *key)
                .cloned()
        });
        ready(r)
    }

    fn put_item<'a>(
        &'a self,
        _a: &'a Access,
        table: &'a str,
        item: &'a Value,
    ) -> BoxFut<'a, CloudResult<()>> {
        log(&self.calls, format!("PutItem {table} {item}"));
        let r = self.table(table).map(|(d, items)| {
            let mut items = items.lock().unwrap_or_else(|e| e.into_inner());
            let k = dynamo::key_of(item, &d.keys);
            items.retain(|i| dynamo::key_of(i, &d.keys) != k);
            items.push(item.clone());
        });
        ready(r)
    }

    fn delete_item<'a>(
        &'a self,
        _a: &'a Access,
        table: &'a str,
        key: &'a Value,
    ) -> BoxFut<'a, CloudResult<()>> {
        log(&self.calls, format!("DeleteItem {table} {key}"));
        let r = self.table(table).map(|(d, items)| {
            items
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|i| dynamo::key_of(i, &d.keys) != *key);
        });
        ready(r)
    }
}

/// A `DescribeTable` fixture: `orders` keyed `customer` (S) + `created`
/// (N), a GSI `by-status` (`status` + `created`), a GSI `by-total`
/// (`total` only) and an LSI `by-customer-total`; and its 250 items -
/// customers `c1` (150) / `c2` (100), `created` 1000 + i, `status`
/// `open` (even i) / `shipped` (odd), `total` i.
pub fn orders_fixture() -> (Value, Vec<Value>) {
    let key = |a: &str, t: &str| json!({"AttributeName": a, "KeyType": t});
    let def = |a: &str, t: &str| json!({"AttributeName": a, "AttributeType": t});
    let table = json!({
        "TableName": "orders",
        "TableStatus": "ACTIVE",
        "ItemCount": 250,
        "KeySchema": [key("customer", "HASH"), key("created", "RANGE")],
        "AttributeDefinitions": [
            def("customer", "S"), def("created", "N"), def("status", "S"), def("total", "N")
        ],
        "GlobalSecondaryIndexes": [
            {"IndexName": "by-status", "KeySchema": [key("status", "HASH"), key("created", "RANGE")]},
            {"IndexName": "by-total", "KeySchema": [key("total", "HASH")]}
        ],
        "LocalSecondaryIndexes": [
            {"IndexName": "by-customer-total", "KeySchema": [key("customer", "HASH"), key("total", "RANGE")]}
        ]
    });
    let items = (0..250)
        .map(|i| {
            json!({
                "customer": {"S": if i < 150 { "c1" } else { "c2" }},
                "created": {"N": (1000 + i).to_string()},
                "status": {"S": if i % 2 == 0 { "open" } else { "shipped" }},
                "total": {"N": i.to_string()},
            })
        })
        .collect();
    (table, items)
}

/// The three sample mocks, and handles to them for call checks.
pub struct Mocks {
    pub kv: Arc<MockKv>,
    pub s3: Arc<MockS3>,
    pub ddb: Arc<MockDynamo>,
    /// The Vault token cache every `backends()` shares (the fake Vault
    /// is real HTTP on loopback: [`vault_fake`]).
    pub vault: Arc<VaultHub>,
    /// ElastiCache: empty by default (the `[aws]` section lists nothing
    /// discovered); [`MockElastiCache::sample`] has three caches.
    pub ec: Arc<MockElastiCache>,
    /// The discovered lists every `backends()` shares.
    pub aws: Arc<AwsLists>,
    /// Lambda + Logs: [`MockLambda::sample`] by default.
    pub lambda: Arc<MockLambda>,
}

impl Mocks {
    /// The sample data.
    pub fn sample() -> Self {
        Self {
            kv: Arc::new(MockKv::sample()),
            s3: Arc::new(MockS3::sample()),
            ddb: Arc::new(MockDynamo::sample()),
            vault: Arc::default(),
            ec: Arc::default(),
            aws: Arc::default(),
            lambda: Arc::new(MockLambda::sample()),
        }
    }

    /// [`MockKv::typed`], the sample S3, and the sample DynamoDB plus the
    /// [`orders_fixture`] table (indexes, typed keys).
    pub fn typed() -> Self {
        let mut ddb = MockDynamo::sample();
        let (table, items) = orders_fixture();
        ddb.add_described(table, items);
        Self {
            kv: Arc::new(MockKv::typed()),
            s3: Arc::new(MockS3::sample()),
            ddb: Arc::new(ddb),
            vault: Arc::default(),
            ec: Arc::default(),
            aws: Arc::default(),
            lambda: Arc::new(MockLambda::sample()),
        }
    }

    /// As [`Backends`] for the tab.
    pub fn backends(&self) -> Backends {
        Backends {
            kv: self.kv.clone(),
            s3: self.s3.clone(),
            ddb: self.ddb.clone(),
            lists: Arc::default(),
            vault: self.vault.clone(),
            ec: self.ec.clone(),
            aws: self.aws.clone(),
            lambda: self.lambda.clone(),
        }
    }
}

/// A profile with fake static keys, a region and a Valkey URL: every
/// view is configured (the mocks ignore the values).
pub fn configured_env(profile: &str) -> CloudEnv {
    CloudEnv::new(
        profile,
        vec![
            ("AWS_REGION".into(), "us-east-1".into()),
            ("AWS_ACCESS_KEY_ID".into(), "AKIAMOCK".into()),
            (
                "AWS_SECRET_ACCESS_KEY".into(),
                "mock-secret-do-not-show".into(),
            ),
            ("VALKEY_URL".into(), "redis://mock.invalid:6379".into()),
        ],
        vec![],
    )
}

// ---------------------------------------------------------------- Adapt

/// The fixture's deployment: its tables are `alpha-adapt-*` (generic
/// names: real ones are discovered from the table list).
pub const ADAPT_DEPLOYMENT: &str = "alpha";
/// The fixture's Valkey namespace (`adaptv2:<env>:<ProviderName>`).
pub const ADAPT_NS: &str = "adaptv2:dev:";
/// A hash under the namespace without `metadata.provider_id`.
pub const ADAPT_NOT_A_PROVIDER: &str = "adaptv2:dev:not-a-provider";

/// The fixture's table for `role`.
pub fn adapt_table(role: crate::adapt::Role) -> String {
    format!("{ADAPT_DEPLOYMENT}{}", role.suffix())
}

/// The fixture's Valkey key of provider `i`.
pub fn adapt_key(i: usize) -> String {
    format!("{ADAPT_NS}{}", adapt_provider(i).1)
}

/// The fixture's user id `n` (`a000001`).
pub fn adapt_user(n: usize) -> String {
    format!("a{n:06}")
}

/// Plain JSON as DynamoDB JSON (`S` / `N` / `BOOL` / `NULL` / `L` / `M`).
pub fn to_av(v: &Value) -> Value {
    match v {
        Value::Null => json!({"NULL": true}),
        Value::Bool(b) => json!({"BOOL": b}),
        Value::Number(n) => json!({"N": n.to_string()}),
        Value::String(s) => json!({"S": s}),
        Value::Array(a) => json!({"L": a.iter().map(to_av).collect::<Vec<_>>()}),
        Value::Object(o) => json!({"M": to_item(&Value::Object(o.clone()))}),
    }
}

/// A plain object as a DynamoDB item.
pub fn to_item(v: &Value) -> Value {
    let mut out = serde_json::Map::new();
    if let Some(o) = v.as_object() {
        for (k, x) in o {
            out.insert(k.clone(), to_av(x));
        }
    }
    Value::Object(out)
}

/// A `DescribeTable` `Table` object: key schema, attribute types, GSIs.
/// `(attribute, HASH | RANGE, S | N)`.
type KeyDefs<'a> = &'a [(&'a str, &'a str, &'a str)];

fn described(name: &str, keys: KeyDefs, gsis: &[(&str, KeyDefs)]) -> Value {
    let ks = |k: KeyDefs| {
        k.iter()
            .map(|(a, t, _)| json!({"AttributeName": a, "KeyType": t}))
            .collect::<Vec<_>>()
    };
    let mut defs: Vec<Value> = Vec::new();
    for (a, _, ty) in keys.iter().chain(gsis.iter().flat_map(|(_, k)| k.iter())) {
        if !defs.iter().any(|d| d["AttributeName"] == *a) {
            defs.push(json!({"AttributeName": a, "AttributeType": ty}));
        }
    }
    json!({
        "TableName": name,
        "TableStatus": "ACTIVE",
        "KeySchema": ks(keys),
        "AttributeDefinitions": defs,
        "GlobalSecondaryIndexes": gsis
            .iter()
            .map(|(n, k)| json!({"IndexName": n, "KeySchema": ks(k)}))
            .collect::<Vec<_>>(),
    })
}

/// The Adapt fixture needs no profile keys: [`configured_env`].
pub fn adapt_env(profile: &str) -> CloudEnv {
    configured_env(profile)
}

/// The fixture's provider `i`: its id and name.
pub fn adapt_provider(i: usize) -> (String, String) {
    (
        format!("{i:04x}c0de-0000-4000-8000-{i:012x}"),
        format!("provider-{i:03}"),
    )
}

/// A fake session token for user `n`: `header.claims.signature`, the
/// signature holding the marker the screen tests look for (never shown).
pub fn adapt_jwt(n: usize, exp_s: i64) -> String {
    let b64 = |v: &Value| {
        use base64::Engine;
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string())
    };
    let claims = json!({
        "aud": "example-aud",
        "companyname": "example",
        "department": format!("dept-{n}"),
        "email": format!("given{n}.family@example.com"),
        "employeeid": format!("e{n:04}"),
        "exp": exp_s,
        "family_name": format!("Family{n}"),
        "given_name": format!("Given{n}"),
        "groups": ["grp-a", "grp-b", format!("grp-{n}")],
    });
    format!(
        "{}.{}.mock-secret-do-not-show-sig{n}",
        b64(&json!({"alg": "none"})),
        b64(&claims)
    )
}

/// `n` providers (`provider-000` ..) across the five `alpha-adapt-*`
/// tables, each with its hash `adaptv2:dev:<name>` (plus
/// `adaptv2:dev:not-a-provider`, a hash without `metadata.provider_id`,
/// and the string `config:flag`), and the users `a000001` .. `a000003`,
/// `a000005` (`a000004` is named but not in the user store). Each
/// provider has versions `1..=2 + i % 3` and a `$LATEST` record created
/// by `a000001`, updated by `a000002`, notifying `a000003, a000004`; an
/// RBAC record (ADMIN `a000001`, RELEASE none, READ a group); installs
/// by `a000001`; a LIVE row. The health cases:
/// - `provider-000`: healthy;
/// - `provider-001`: `LATEST` newer than LIVE, the newest install
///   FAILED (with an `errorMessage`), LIVE = the COMPLETED one before;
/// - `provider-002`: disabled with a LIVE runtime, no RBAC record;
/// - `provider-003`: the hash's `metadata.version` behind LIVE, a
///   STAGING row, no ADMIN user, the LIVE install IN_PROGRESS;
/// - `provider-004`: its install records carry no `provider_id` (the
///   index page is empty), the LIVE one resolves by `GetItem`;
/// - `provider-005`: the LIVE `install_id` has no install record; the
///   installer `a000005`'s API key has expired.
///
/// `readme` > 0 makes `provider-000`'s README (`LATEST` and the hash)
/// that many bytes. Times are relative to now.
pub fn adapt_mocks(n: usize, readme: usize) -> Mocks {
    use crate::adapt::{LATEST_VERSION, Role, now_ms};
    let now = now_ms();
    let h = 3_600_000_i64;
    let mut providers = Vec::new();
    let mut rbac = Vec::new();
    let mut installs = Vec::new();
    let mut runtime = Vec::new();
    let mut keys = BTreeMap::new();
    for i in 0..n {
        let (id, name) = adapt_provider(i);
        let k = 2 + (i % 3) as i64;
        let mappings = |v: i64, big: usize| {
            let readme = if big > 0 {
                let mut t = format!("# {name}\n\nversion {v}\n\n");
                let line = "This provider maps the request onto the datasource and back.\n";
                while t.len() < big {
                    t.push_str(line);
                }
                t
            } else {
                format!("# {name}\n\nversion {v}\n\n- maps the request\n- maps the response\n")
            };
            json!({
                "schema": format!("{{\"type\":\"object\",\"version\":{v}}}"),
                "datasource": format!("{{\"url\":\"https://backend.example.com/{name}\",\"timeout\":{}}}", 10 + v),
                "req.j2": format!("{{{{ request.body }}}} v{v}\n"),
                "res.j2": format!("{{{{ response.body | tojson }}}}\nline 2\nversion {v}\n"),
                "README": readme,
            })
        };
        let big = if i == 0 { readme } else { 0 };
        let record = |v: u64, maps: Value| {
            to_item(&json!({
                "id": id,
                "name": name,
                "type": "rest",
                "version": v,
                "latestVersion": k,
                "checksum": format!("sha-{i}-{v}"),
                "changeGroup": format!("cg-{}", i % 5),
                "acl": {"BU": [format!("bu-{}", i % 2)]},
                "workspaces": ["ws-a", "ws-b"],
                "installNotificationList": [format!("{}, {}", adapt_user(3), adapt_user(4))],
                "createdAt": now - (i as i64 + 10) * 24 * h,
                "createdBy": adapt_user(1),
                "updatedAt": now - (i as i64 + 1) * h,
                "updatedBy": adapt_user(2),
                "disabled": i == 2,
                "disabledBy": if i == 2 { adapt_user(2) } else { String::new() },
                "mappings": maps,
            }))
        };
        providers.push(record(LATEST_VERSION, mappings(k + 1, big)));
        for v in 1..=k {
            providers.push(record(v as u64, mappings(v, 0)));
        }
        if i != 2 {
            let admins: Vec<String> = if i == 3 {
                Vec::new()
            } else {
                vec![adapt_user(1)]
            };
            rbac.push(to_item(&json!({
                "entityId": id,
                "type": "PROVIDER",
                "rbac": [
                    {"role": "ADMIN", "users": admins, "activeDirectoryGroups": ["grp-admins"]},
                    {"role": "RELEASE", "users": [], "activeDirectoryGroups": []},
                    {"role": "READ", "users": [adapt_user(2)], "activeDirectoryGroups": ["grp-all"]},
                ],
            })));
        }
        let live = if i == 1 { k - 1 } else { k };
        let installer = if i == 5 { adapt_user(5) } else { adapt_user(1) };
        let install = |n: usize, v: i64, status: &str, ago: i64, err: &str| {
            let mut x = json!({
                "install_id": format!("inst-{i:03}-{n}"),
                "provider_id": id,
                "status": status,
                "installedBy": installer,
                "createdAt": now - ago,
                "updatedAt": now - ago + 60_000,
                "metadata": {"acl": {"BU": ["bu-0"]}, "change_group": format!("cg-{}", i % 5), "installed_at": now - ago, "provider_id": id, "version": v},
            });
            if !err.is_empty() {
                x["errorMessage"] = json!(err);
            }
            if i == 4 {
                // Not on the provider-id index (a sparse GSI).
                x.as_object_mut().unwrap().remove("provider_id");
            }
            to_item(&x)
        };
        match i {
            1 => {
                installs.push(install(
                    2,
                    k,
                    "FAILED",
                    2 * h,
                    "template render failed: res.j2 line 3",
                ));
                installs.push(install(1, live, "COMPLETED", 30 * h, ""));
            }
            3 => {
                installs.push(install(1, k, "IN_PROGRESS", 2 * h, ""));
                installs.push(install(0, k - 1, "COMPLETED", 50 * h, ""));
            }
            _ => {
                installs.push(install(1, k, "COMPLETED", 2 * h + i as i64 * 60_000, ""));
                installs.push(install(0, k - 1, "COMPLETED", 50 * h, ""));
            }
        }
        let live_install = if i == 5 {
            format!("inst-{i:03}-9")
        } else {
            format!("inst-{i:03}-1")
        };
        let row = |seg: &str, v: i64, inst: &str| {
            to_item(&json!({
                "provider_id": id,
                "segment": seg,
                "name": name,
                "install_id": inst,
                "createdAt": now - 2 * h,
                "metadata": {"provider_id": id, "version": v, "acl": {"BU": ["bu-0"]}, "change_group": format!("cg-{}", i % 5), "installed_at": now - 2 * h},
                "mappings": mappings(v, 0),
            }))
        };
        runtime.push(row("LIVE", live, &live_install));
        if i == 3 {
            runtime.push(row("STAGING", k, &format!("inst-{i:03}-1")));
        }
        let meta = if i == 3 { live - 1 } else { live };
        let m = mappings(live, big);
        let field = |k: &str| m[k].as_str().unwrap_or_default().to_string();
        keys.insert(
            adapt_key(i),
            (
                MockValue::Hash(vec![
                    ("datasource".into(), field("datasource")),
                    (
                        "metadata".into(),
                        json!({"provider_id": id, "version": meta, "acl": {"BU": ["bu-0"]}, "change_group": format!("cg-{}", i % 5), "installed_at": now - 2 * h}).to_string(),
                    ),
                    ("schema".into(), field("schema")),
                    ("req.j2".into(), field("req.j2")),
                    ("resp.j2".into(), field("res.j2")),
                    ("README".into(), field("README")),
                ]),
                -1,
            ),
        );
    }
    keys.insert(
        ADAPT_NOT_A_PROVIDER.into(),
        (
            MockValue::Hash(vec![
                ("README".into(), "# not a provider".into()),
                ("metadata".into(), json!({"version": 1}).to_string()),
            ]),
            -1,
        ),
    );
    keys.insert("config:flag".into(), (MockValue::Str("on".into()), -1));
    let user = |n: usize, key_exp: i64| {
        to_item(&json!({
            "userId": adapt_user(n),
            "apiKey": format!("mock-secret-do-not-show-key{n}"),
            "apiKeyExpiresAt": key_exp,
            "session": {
                "expiresAt": now + 8 * h,
                "jwt": adapt_jwt(n, (now + 8 * h) / 1000),
            },
        }))
    };
    let users = vec![
        user(1, now + 30 * 24 * h),
        user(2, now + 30 * 24 * h),
        user(3, now + 30 * 24 * h),
        user(5, now - 24 * h),
    ];
    let mut ddb = MockDynamo {
        tables: BTreeMap::new(),
        page: 100,
        calls: Mutex::new(Vec::new()),
        bodies: Mutex::new(Vec::new()),
    };
    ddb.add_described(
        described(
            &adapt_table(Role::Provider),
            &[("id", "HASH", "S"), ("version", "RANGE", "N")],
            &[("provider-version-index", &[("version", "HASH", "N")])],
        ),
        providers,
    );
    ddb.add_described(
        described(&adapt_table(Role::Rbac), &[("entityId", "HASH", "S")], &[]),
        rbac,
    );
    ddb.add_described(
        described(
            &adapt_table(Role::Install),
            &[("install_id", "HASH", "S")],
            &[(
                "provider-id-index",
                &[("provider_id", "HASH", "S"), ("createdAt", "RANGE", "N")],
            )],
        ),
        installs,
    );
    ddb.add_described(
        described(
            &adapt_table(Role::Runtime),
            &[("provider_id", "HASH", "S"), ("segment", "RANGE", "S")],
            &[],
        ),
        runtime,
    );
    ddb.add_described(
        described(&adapt_table(Role::User), &[("userId", "HASH", "S")], &[]),
        users,
    );
    // An unrelated table in the list.
    ddb.add_table("orders", 0);
    Mocks {
        kv: Arc::new(MockKv {
            keys,
            calls: Mutex::new(Vec::new()),
            get_delay: None,
            targets: Mutex::new(Vec::new()),
        }),
        s3: Arc::new(MockS3::sample()),
        ddb: Arc::new(ddb),
        vault: Arc::default(),
        ec: Arc::default(),
        aws: Arc::default(),
        lambda: Arc::new(crate::mock::MockLambda::sample()),
    }
}

/// A backend that is down: every call of all three clients fails with
/// its message (and is logged, so a test can see what was tried).
pub struct Down {
    pub msg: String,
    pub calls: Mutex<Vec<String>>,
}

impl Down {
    /// Every call answers `Err(msg)`.
    pub fn new(msg: impl Into<String>) -> Self {
        Self {
            msg: msg.into(),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn fail<'a, T: Send + 'a>(&self, call: &str) -> BoxFut<'a, CloudResult<T>> {
        log(&self.calls, call.to_string());
        ready(Err(self.msg.clone()))
    }
}

impl ElastiCache for Down {
    fn serverless_caches<'a>(
        &'a self,
        _: &'a Access,
        _: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<Page<AwsCache>>> {
        self.fail(elasticache::SERVERLESS)
    }
    fn replication_groups<'a>(
        &'a self,
        _: &'a Access,
        _: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<Page<AwsCache>>> {
        self.fail(elasticache::GROUPS)
    }
    fn users<'a>(
        &'a self,
        _: &'a Access,
        _: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<Page<CacheUser>>> {
        self.fail(elasticache::USERS)
    }
}

/// ElastiCache in memory: the caches and users it describes, paged
/// like the real API (`page` records a page, `next` = the offset), the
/// actions it refuses (`deny`: an `AccessDenied` 403 line), and every
/// call (`<Action> <marker or ->`).
#[derive(Default)]
pub struct MockElastiCache {
    pub serverless: Vec<AwsCache>,
    pub groups: Vec<AwsCache>,
    pub users: Vec<CacheUser>,
    /// Records per page (`0`: the real API's sizes).
    pub page: usize,
    pub deny: Vec<&'static str>,
    /// Every call fails with this (offline).
    pub down: Mutex<Option<String>>,
    pub calls: Mutex<Vec<String>>,
}

/// A sample serverless cache, replication group or user.
pub fn ec_serverless(name: &str, group: &str) -> AwsCache {
    AwsCache {
        name: name.into(),
        host: format!("{name}-x1y2z3.serverless.use1.cache.amazonaws.com"),
        port: 6379,
        serverless: true,
        engine: "valkey".into(),
        status: "available".into(),
        user_groups: vec![group.into()],
        transit_encryption: true,
        ..AwsCache::default()
    }
}

/// See [`ec_serverless`]: cluster mode = the configuration endpoint.
pub fn ec_group(id: &str, cluster: bool, group: &str) -> AwsCache {
    AwsCache {
        name: id.into(),
        host: if cluster {
            format!("clustercfg.{id}.abc123.use1.cache.amazonaws.com")
        } else {
            format!("master.{id}.abc123.use1.cache.amazonaws.com")
        },
        port: 6379,
        serverless: false,
        engine: "valkey".into(),
        status: "available".into(),
        user_groups: vec![group.into()],
        cluster_mode: cluster,
        transit_encryption: true,
        ..AwsCache::default()
    }
}

/// See [`ec_serverless`].
pub fn ec_user(name: &str, auth: &str, groups: &[&str]) -> CacheUser {
    CacheUser {
        id: name.into(),
        name: name.into(),
        auth: auth.into(),
        status: "active".into(),
        groups: groups.iter().map(|g| g.to_string()).collect(),
    }
}

impl MockElastiCache {
    /// `sess` (serverless, group `g-sess`), `orders` (cluster mode,
    /// `g-orders`), `legacy` (one shard, `g-none`); users `app` (IAM, in
    /// `g-sess` and `g-orders`), `ops` (password, `g-sess`), `svc` (IAM,
    /// no group).
    pub fn sample() -> Self {
        Self {
            serverless: vec![ec_serverless("sess", "g-sess")],
            groups: vec![
                ec_group("orders", true, "g-orders"),
                ec_group("legacy", false, "g-none"),
            ],
            users: vec![
                ec_user("app", "iam", &["g-sess", "g-orders"]),
                ec_user("ops", "password", &["g-sess"]),
                ec_user("svc", "iam", &[]),
            ],
            ..Self::default()
        }
    }

    fn page_of<'a, T: Clone + Send + 'a>(
        &self,
        action: &'static str,
        all: &[T],
        size: usize,
        next: Option<&str>,
    ) -> BoxFut<'a, CloudResult<Page<T>>> {
        log(&self.calls, format!("{action} {}", next.unwrap_or("-")));
        if let Some(e) = self.down.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            return ready(Err(e));
        }
        if self.deny.contains(&action) {
            return ready(Err(format!(
                "elasticache 403 {action}: AccessDenied: User: arn:aws:sts::111111111111:assumed-role/reader/me is not authorized to perform: elasticache:{action} (request id mock-1)"
            )));
        }
        let size = if self.page == 0 { size } else { self.page };
        let from: usize = next.and_then(|n| n.parse().ok()).unwrap_or(0);
        let items: Vec<T> = all.iter().skip(from).take(size).cloned().collect();
        let to = from + items.len();
        let next = (to < all.len()).then(|| to.to_string());
        ready(Ok(Page { items, next }))
    }

    /// The calls made so far.
    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Every call fails with `msg` from now on (`None`: back up).
    pub fn set_down(&self, msg: Option<&str>) {
        *self.down.lock().unwrap_or_else(|e| e.into_inner()) = msg.map(str::to_string);
    }
}

impl ElastiCache for MockElastiCache {
    fn serverless_caches<'a>(
        &'a self,
        _: &'a Access,
        next: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<Page<AwsCache>>> {
        self.page_of(
            elasticache::SERVERLESS,
            &self.serverless,
            elasticache::SERVERLESS_PAGE,
            next,
        )
    }
    fn replication_groups<'a>(
        &'a self,
        _: &'a Access,
        next: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<Page<AwsCache>>> {
        self.page_of(
            elasticache::GROUPS,
            &self.groups,
            elasticache::RECORDS_PAGE,
            next,
        )
    }
    fn users<'a>(
        &'a self,
        _: &'a Access,
        next: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<Page<CacheUser>>> {
        self.page_of(
            elasticache::USERS,
            &self.users,
            elasticache::RECORDS_PAGE,
            next,
        )
    }
}

impl KvBrowser for Down {
    fn scan<'a>(
        &'a self,
        _: &'a Access,
        _: u64,
        _: &'a str,
        _: u32,
    ) -> BoxFut<'a, CloudResult<ScanPage>> {
        self.fail("SCAN")
    }
    fn key_type<'a>(&'a self, _: &'a Access, _: &'a str) -> BoxFut<'a, CloudResult<String>> {
        self.fail("TYPE")
    }
    fn ttl<'a>(&'a self, _: &'a Access, _: &'a str) -> BoxFut<'a, CloudResult<i64>> {
        self.fail("TTL")
    }
    fn get<'a>(&'a self, _: &'a Access, _: &'a str) -> BoxFut<'a, CloudResult<Option<Vec<u8>>>> {
        self.fail("GET")
    }
    fn hgetall<'a>(&'a self, _: &'a Access, _: &'a str) -> BoxFut<'a, CloudResult<Pairs>> {
        self.fail("HGETALL")
    }
    fn lrange<'a>(
        &'a self,
        _: &'a Access,
        _: &'a str,
        _: i64,
        _: i64,
    ) -> BoxFut<'a, CloudResult<Vec<Vec<u8>>>> {
        self.fail("LRANGE")
    }
    fn smembers<'a>(&'a self, _: &'a Access, _: &'a str) -> BoxFut<'a, CloudResult<Vec<Vec<u8>>>> {
        self.fail("SMEMBERS")
    }
    fn zrange<'a>(
        &'a self,
        _: &'a Access,
        _: &'a str,
        _: i64,
        _: i64,
    ) -> BoxFut<'a, CloudResult<Scored>> {
        self.fail("ZRANGE")
    }
    fn info<'a>(&'a self, _: &'a Access) -> BoxFut<'a, CloudResult<String>> {
        self.fail("INFO")
    }
    fn ping<'a>(&'a self, _: &'a Access) -> BoxFut<'a, CloudResult<String>> {
        self.fail("PING")
    }
}

impl ObjectStore for Down {
    fn list_buckets<'a>(&'a self, _: &'a Access) -> BoxFut<'a, CloudResult<Vec<Bucket>>> {
        self.fail("ListBuckets")
    }
    fn list<'a>(
        &'a self,
        _: &'a Access,
        _: &'a str,
        _: &'a str,
        _: Option<&'a str>,
        _: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<ListPage>> {
        self.fail("List")
    }
    fn head<'a>(
        &'a self,
        _: &'a Access,
        _: &'a str,
        _: &'a str,
    ) -> BoxFut<'a, CloudResult<ObjectMeta>> {
        self.fail("Head")
    }
    fn get_range<'a>(
        &'a self,
        _: &'a Access,
        _: &'a str,
        _: &'a str,
        _: u64,
        _: u64,
    ) -> BoxFut<'a, CloudResult<Vec<u8>>> {
        self.fail("Get")
    }
    fn put<'a>(
        &'a self,
        _: &'a Access,
        _: &'a str,
        _: &'a str,
        _: Vec<u8>,
    ) -> BoxFut<'a, CloudResult<()>> {
        self.fail("Put")
    }
    fn delete<'a>(&'a self, _: &'a Access, _: &'a str, _: &'a str) -> BoxFut<'a, CloudResult<()>> {
        self.fail("Delete")
    }
}

impl TableStore for Down {
    fn list_tables<'a>(
        &'a self,
        _: &'a Access,
        _: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<TablesPage>> {
        self.fail("ListTables")
    }
    fn describe<'a>(&'a self, _: &'a Access, _: &'a str) -> BoxFut<'a, CloudResult<TableDesc>> {
        self.fail("DescribeTable")
    }
    fn scan<'a>(
        &'a self,
        _: &'a Access,
        _: &'a str,
        _: Option<&'a Compiled>,
        _: u32,
        _: Option<&'a Value>,
    ) -> BoxFut<'a, CloudResult<ItemsPage>> {
        self.fail("Scan")
    }
    fn query<'a>(
        &'a self,
        _: &'a Access,
        _: &'a str,
        _: &'a QuerySpec,
        _: u32,
        _: Option<&'a Value>,
    ) -> BoxFut<'a, CloudResult<ItemsPage>> {
        self.fail("Query")
    }
    fn get_item<'a>(
        &'a self,
        _: &'a Access,
        _: &'a str,
        _: &'a Value,
    ) -> BoxFut<'a, CloudResult<Option<Value>>> {
        self.fail("GetItem")
    }
    fn put_item<'a>(
        &'a self,
        _: &'a Access,
        _: &'a str,
        _: &'a Value,
    ) -> BoxFut<'a, CloudResult<()>> {
        self.fail("PutItem")
    }
    fn delete_item<'a>(
        &'a self,
        _: &'a Access,
        _: &'a str,
        _: &'a Value,
    ) -> BoxFut<'a, CloudResult<()>> {
        self.fail("DeleteItem")
    }
}

/// An in-memory [`kludge_storage::KvStore`] (tables of sorted rows), for
/// the stored-credentials tests: no database, no disk.
#[derive(Default)]
pub struct MemStore(Mutex<MemTables>);

type MemTables = BTreeMap<String, BTreeMap<Vec<u8>, Vec<u8>>>;

impl MemStore {
    /// A shareable handle.
    pub fn handle() -> kludge_storage::KvHandle {
        Arc::new(Self::default())
    }
}

impl kludge_storage::KvStore for MemStore {
    fn get(&self, table: &str, key: &[u8]) -> kludge_storage::StorageResult<Option<Vec<u8>>> {
        let m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        Ok(m.get(table).and_then(|t| t.get(key)).cloned())
    }
    fn put(&self, table: &str, key: &[u8], value: &[u8]) -> kludge_storage::StorageResult<()> {
        let mut m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        m.entry(table.to_string())
            .or_default()
            .insert(key.to_vec(), value.to_vec());
        Ok(())
    }
    fn delete(&self, table: &str, key: &[u8]) -> kludge_storage::StorageResult<()> {
        let mut m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(t) = m.get_mut(table) {
            t.remove(key);
        }
        Ok(())
    }
    fn iter(
        &self,
        table: &str,
        skip: usize,
        limit: usize,
    ) -> kludge_storage::StorageResult<Vec<(Vec<u8>, Vec<u8>)>> {
        let m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        Ok(m.get(table)
            .map(|t| {
                t.iter()
                    .skip(skip)
                    .take(limit)
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            })
            .unwrap_or_default())
    }
    fn iter_keys(
        &self,
        table: &str,
        skip: usize,
        limit: usize,
    ) -> kludge_storage::StorageResult<Vec<Vec<u8>>> {
        Ok(self
            .iter(table, skip, limit)?
            .into_iter()
            .map(|(k, _)| k)
            .collect())
    }
    fn len(&self, table: &str) -> kludge_storage::StorageResult<usize> {
        let m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        Ok(m.get(table).map_or(0, |t| t.len()))
    }
    fn clear(&self, table: &str) -> kludge_storage::StorageResult<()> {
        let mut m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        m.remove(table);
        Ok(())
    }
    fn tables(&self) -> kludge_storage::StorageResult<Vec<String>> {
        let m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        Ok(m.keys().cloned().collect())
    }
    fn flush(&self) -> kludge_storage::StorageResult<()> {
        Ok(())
    }
}

/// Tests and the glyph guard: a `CLOUD_LOGIN_CMD` script in `dir` that
/// counts its runs in `dir/n`, waits `delay` seconds, then exits `code`
/// (non-zero: `denied by the fake` on stderr) or prints credential-process
/// JSON without an `Expiration` (so `CLOUD_TOKEN_TTL_MIN` decides).
/// Returns the script and the counter file.
#[doc(hidden)]
pub fn login_script(
    dir: &std::path::Path,
    delay: &str,
    code: i32,
) -> (std::path::PathBuf, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir).expect("script dir");
    let n = dir.join("n");
    let body = if code == 0 {
        r#"printf '{"AccessKeyId":"ASIA%s","SecretAccessKey":"tab-secret-do-not-show","SessionToken":"tok%s"}\n' "$c" "$c""#
            .to_string()
    } else {
        format!("echo 'denied by the fake' >&2\nexit {code}")
    };
    let script = dir.join("login.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nc=$(cat '{0}' 2>/dev/null || echo 0); c=$((c+1)); echo $c > '{0}'\nsleep {delay}\n{body}\n",
            n.display()
        ),
    )
    .expect("script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    (script, n)
}

/// How often a [`login_script`] ran.
#[doc(hidden)]
pub fn script_runs(counter: &std::path::Path) -> u32 {
    std::fs::read_to_string(counter)
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}
