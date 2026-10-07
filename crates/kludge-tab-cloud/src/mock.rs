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
use crate::s3::{Bucket, ListPage, ObjectMeta, ObjectStore, S3Object};
use crate::valkey::{KvBrowser, Pairs, ScanPage, Scored, glob};

fn log(calls: &Mutex<Vec<String>>, s: String) {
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
        let t = match self.val(key) {
            Some(MockValue::Str(_)) => "string",
            Some(MockValue::Hash(_)) => "hash",
            Some(MockValue::List(_)) => "list",
            Some(MockValue::Set(_)) => "set",
            Some(MockValue::Zset(_)) => "zset",
            None => "none",
        };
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
        let v = match self.val(key) {
            Some(MockValue::Hash(h)) => h
                .iter()
                .map(|(f, v)| (f.clone().into_bytes(), v.clone().into_bytes()))
                .collect(),
            _ => Vec::new(),
        };
        ready(Ok(v))
    }

    fn lrange<'a>(
        &'a self,
        _a: &'a Access,
        key: &'a str,
        _start: i64,
        _stop: i64,
    ) -> BoxFut<'a, CloudResult<Vec<Vec<u8>>>> {
        let v = match self.val(key) {
            Some(MockValue::List(l)) => l.iter().map(|s| s.clone().into_bytes()).collect(),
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
        _start: i64,
        _stop: i64,
    ) -> BoxFut<'a, CloudResult<Scored>> {
        let v = match self.val(key) {
            Some(MockValue::Zset(z)) => z
                .iter()
                .map(|(m, s)| (m.clone().into_bytes(), s.to_string()))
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

/// Tables of DynamoDB-JSON items; scan pages of `page`.
pub struct MockDynamo {
    pub tables: BTreeMap<String, (TableDesc, Mutex<Vec<Value>>)>,
    pub page: usize,
    pub calls: Mutex<Vec<String>>,
}

impl MockDynamo {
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
        limit: u32,
        start: Option<&'a Value>,
    ) -> BoxFut<'a, CloudResult<ItemsPage>> {
        log(&self.calls, format!("Scan {table}"));
        let r = self.table(table).map(|(d, items)| {
            let items = items.lock().unwrap_or_else(|e| e.into_inner());
            let from = start
                .and_then(|s| items.iter().position(|i| dynamo::key_of(i, &d.keys) == *s))
                .map_or(0, |p| p + 1);
            let n = (limit as usize).min(self.page).max(1);
            let page: Vec<Value> = items.iter().skip(from).take(n).cloned().collect();
            let next =
                (from + n < items.len()).then(|| dynamo::key_of(&page[page.len() - 1], &d.keys));
            ItemsPage {
                count: page.len() as u64,
                scanned: page.len() as u64,
                items: page,
                next,
            }
        });
        ready(r)
    }

    fn query<'a>(
        &'a self,
        a: &'a Access,
        table: &'a str,
        _q: &'a QuerySpec,
        limit: u32,
        start: Option<&'a Value>,
    ) -> BoxFut<'a, CloudResult<ItemsPage>> {
        self.scan(a, table, limit, start)
    }

    fn get_item<'a>(
        &'a self,
        _a: &'a Access,
        table: &'a str,
        key: &'a Value,
    ) -> BoxFut<'a, CloudResult<Option<Value>>> {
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

/// The three sample mocks, and handles to them for call checks.
pub struct Mocks {
    pub kv: Arc<MockKv>,
    pub s3: Arc<MockS3>,
    pub ddb: Arc<MockDynamo>,
}

impl Mocks {
    /// The sample data.
    pub fn sample() -> Self {
        Self {
            kv: Arc::new(MockKv::sample()),
            s3: Arc::new(MockS3::sample()),
            ddb: Arc::new(MockDynamo::sample()),
        }
    }

    /// As [`Backends`] for the tab.
    pub fn backends(&self) -> Backends {
        Backends {
            kv: self.kv.clone(),
            s3: self.s3.clone(),
            ddb: self.ddb.clone(),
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
/// the stored-credentials tests: no Lance, no disk.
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
