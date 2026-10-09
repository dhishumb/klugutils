//! Work the views ask for, run on the shared runtime: [`Job`] in,
//! [`Outcome`] out (through the tab's channel, merged in `poll`). A long
//! job (an export, a value search) also sends partial outcomes through
//! `progress` as it goes; it checks its cancel flag between steps.
//! Detail bodies are laid out here (`JsonDoc::build`), never on the
//! session thread.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use kludge_buffer::json_view::JsonDoc;
use serde_json::Value;

use crate::Backends;
use crate::auth::CloudEnv;
use crate::aws::{Access, CloudResult};
use crate::detail::{KvTable, Ranged};
use crate::dynamo::{self, ItemSource, ItemsPage, QuerySpec, TableDesc, TablesPage};
use crate::export::{self, ExportSpec};
use crate::s3::{self, Bucket, ListPage, ObjectMeta};
use crate::scoped;
use crate::valkey::{self, PageAt, ScanPage, Shape, Typed};

/// Which of the four views.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ViewId {
    Valkey,
    S3,
    Dynamo,
    /// Providers across Valkey + DynamoDB (`views/adapt.rs`).
    Adapt,
}

impl ViewId {
    /// All four: `1` .. `3`, then Adapt (no digit; opened by `A`).
    pub const ALL: [ViewId; 4] = [ViewId::Valkey, ViewId::S3, ViewId::Dynamo, ViewId::Adapt];

    /// Position in [`ViewId::ALL`].
    pub fn index(self) -> usize {
        match self {
            ViewId::Valkey => 0,
            ViewId::S3 => 1,
            ViewId::Dynamo => 2,
            ViewId::Adapt => 3,
        }
    }

    /// The strip label.
    pub fn label(self) -> &'static str {
        match self {
            ViewId::Valkey => "Valkey",
            ViewId::S3 => "S3",
            ViewId::Dynamo => "DynamoDB",
            ViewId::Adapt => "Adapt",
        }
    }
}

/// What an Adapt job's answer is for (the view merges it by this).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdaptTag {
    /// Every `$LATEST` record (the list).
    Providers,
    /// The `<prefix>*` keys (the list's Valkey half).
    CacheKeys,
    /// The runtime registry, `LIVE` then `STAGING`.
    Registry,
    /// The newest install of each provider id (one query each).
    LastInstalls(Vec<String>),
    /// `metadata` of each listed hash key.
    CacheMeta(Vec<String>),
    /// A section of the selected provider (`gen`: the selection).
    Part { generation: u64, part: AdaptPart },
}

/// A section's store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdaptPart {
    Versions,
    Rbac,
    Installs,
    Runtime,
    Cache,
    Extra(usize),
}

/// What an Adapt job reads. Every DynamoDB read is a `Query`.
#[derive(Clone, Debug)]
pub enum AdaptWork {
    /// `specs` on `table`, each up to `pages` pages.
    Query {
        table: String,
        specs: Vec<QuerySpec>,
        pages: usize,
    },
    /// `SCAN MATCH pattern` to the end.
    Scan { pattern: String },
    /// `HGETALL key` (empty = no such key).
    Hash { key: String },
    /// `HGET key field` per key.
    Field { keys: Vec<String>, field: String },
}

impl AdaptWork {
    /// Does it talk to Valkey (the Adapt connection) rather than DynamoDB?
    pub fn valkey(&self) -> bool {
        !matches!(self, AdaptWork::Query { .. })
    }
}

/// An Adapt job's answer.
#[derive(Clone, Debug)]
pub enum AdaptData {
    /// Plain-JSON items per spec, in spec order.
    Items(Vec<Vec<Value>>),
    Keys(Vec<String>),
    /// The hash's `(field, value)`s; `None` = no such key.
    Hash(Option<Vec<(String, String)>>),
    /// One value per key asked.
    Fields(Vec<Option<String>>),
}

/// Keys per `SCAN` call, and the calls one job makes at most.
pub const SCAN_COUNT: u32 = 1000;
const SCAN_CALLS: usize = 20;
/// A job stops scanning once it has this many keys (the next page is
/// "load more").
pub const SCAN_BATCH: usize = 1000;
/// Items per DynamoDB request, and the items one job gathers (several
/// requests when the 1 MB response limit cuts them short).
pub const ITEMS_PAGE: u32 = 1000;
pub const ITEMS_BATCH: usize = 1000;
const ITEMS_CALLS: usize = 20;
/// The S3 detail reads an object in ranges of this much (`m` for the
/// next one); the whole is windowed either way.
pub const PREVIEW_BYTES: u64 = 1024 * 1024;
/// The detail reads at most this much of one object (`s` exports all).
pub const DETAIL_MAX: u64 = 16 * 1024 * 1024;
/// A value search reports progress every this many keys.
const VALUE_PROGRESS: usize = 50;

/// One unit of work.
#[derive(Clone, Debug)]
pub enum Job {
    KvScan {
        cursor: u64,
        pattern: String,
        append: bool,
    },
    /// `TYPE` + `TTL` of listed keys (the middle pane's labels).
    KvMeta {
        keys: Vec<String>,
    },
    /// The key's value, typed (`valkey::inspect_typed`).
    KvInspect {
        key: String,
    },
    /// `m` in a typed collection: the page at `at`.
    KvMore {
        key: String,
        at: PageAt,
        len: Option<i64>,
    },
    /// `?`: which of `keys` hold `query` in their value.
    KvValueSearch {
        keys: Vec<String>,
        query: String,
        cancel: Arc<AtomicBool>,
        search_id: u64,
    },
    S3Buckets,
    S3List {
        bucket: String,
        prefix: String,
        token: Option<String>,
    },
    S3Open {
        bucket: String,
        key: String,
    },
    /// The next range of an object already open.
    S3Range(Ranged),
    S3Put {
        bucket: String,
        key: String,
        path: PathBuf,
    },
    S3Delete {
        bucket: String,
        key: String,
    },
    DdbTables,
    DdbOpen {
        table: String,
    },
    /// Items of `table` from `source` (a filtered scan, a query): the
    /// first page (`start: None`, replacing the pane) or the next.
    DdbItems {
        table: String,
        keys: Vec<(String, String)>,
        source: ItemSource,
        start: Option<Value>,
    },
    DdbPut {
        table: String,
        item: Value,
    },
    DdbDelete {
        table: String,
        key: Value,
    },
    /// An Adapt read (a store failure is in the outcome, never the job's
    /// error: one store down never blocks the others).
    Adapt {
        tag: AdaptTag,
        work: AdaptWork,
    },
    /// `s`: write `spec` to `path` (never over a file unless `overwrite`).
    Export {
        view: ViewId,
        spec: ExportSpec,
        path: PathBuf,
        overwrite: bool,
        cancel: Arc<AtomicBool>,
    },
}

impl Job {
    /// The view the result belongs to.
    pub fn view(&self) -> ViewId {
        match self {
            Job::KvScan { .. }
            | Job::KvMeta { .. }
            | Job::KvInspect { .. }
            | Job::KvMore { .. }
            | Job::KvValueSearch { .. } => ViewId::Valkey,
            Job::S3Buckets
            | Job::S3List { .. }
            | Job::S3Open { .. }
            | Job::S3Range(_)
            | Job::S3Put { .. }
            | Job::S3Delete { .. } => ViewId::S3,
            Job::Export { view, .. } => *view,
            Job::Adapt { .. } => ViewId::Adapt,
            _ => ViewId::Dynamo,
        }
    }

    /// Does it write to the cloud (`[cloud] allow_writes`)? An export
    /// writes a local file: not gated.
    pub fn is_write(&self) -> bool {
        matches!(
            self,
            Job::S3Put { .. } | Job::S3Delete { .. } | Job::DdbPut { .. } | Job::DdbDelete { .. }
        )
    }

    /// Does it load the middle pane (a first page or the next)?
    pub fn is_page(&self) -> bool {
        matches!(
            self,
            Job::KvScan { .. } | Job::S3List { .. } | Job::DdbOpen { .. } | Job::DdbItems { .. }
        )
    }

    /// Does it need AWS credentials (fetched before the call)?
    pub fn needs_creds(&self, env: &CloudEnv) -> bool {
        match self {
            Job::Adapt { work, .. } if work.valkey() => valkey::needs_creds(env),
            _ if self.view() == ViewId::Valkey => valkey::needs_creds(env),
            _ => true,
        }
    }

    /// An Adapt job that reads Valkey (it runs against the Adapt
    /// connection).
    pub fn adapt_valkey(&self) -> bool {
        matches!(self, Job::Adapt { work, .. } if work.valkey())
    }
}

/// A finished job (or, from a long one, a partial result).
#[derive(Clone, Debug)]
pub enum Outcome {
    KvScan {
        pattern: String,
        page: ScanPage,
        append: bool,
    },
    /// `(key, type, ttl)` per key asked.
    KvMeta(Vec<(String, String, i64)>),
    /// A key read typed: the facts, its doc laid out, and the table of a
    /// collection.
    KvDetail {
        typed: Typed,
        doc: Arc<JsonDoc>,
        table: Option<KvTable>,
    },
    /// The next page of a typed collection.
    KvMore {
        key: String,
        shape: Shape,
        next: Option<PageAt>,
    },
    /// Value-search hits since the last report; `done` on the last.
    KvValueHits {
        search_id: u64,
        checked: usize,
        total: usize,
        hits: Vec<String>,
        done: bool,
        cancelled: bool,
    },
    /// The bucket list; `configured` when it came from the profile
    /// (`S3_BUCKETS`, or the prefixes after an `AccessDenied`).
    S3Buckets {
        buckets: Vec<Bucket>,
        configured: bool,
    },
    S3List {
        bucket: String,
        prefix: String,
        page: ListPage,
        append: bool,
    },
    S3Object {
        bucket: String,
        key: String,
        meta: String,
        doc: Arc<JsonDoc>,
        ranged: Option<Ranged>,
    },
    /// The table list; `configured` when it came from the profile
    /// (`DYNAMODB_TABLES`, or `AWS_DYNAMODB_TABLES` after an
    /// `AccessDenied`).
    DdbTables { page: TablesPage, configured: bool },
    DdbTable {
        desc: TableDesc,
        page: ItemsPage,
        rows: Vec<String>,
        hay: Vec<String>,
    },
    /// Items from `source`; `append` = a next page.
    DdbItems {
        table: String,
        source: ItemSource,
        page: ItemsPage,
        rows: Vec<String>,
        hay: Vec<String>,
        append: bool,
    },
    /// A write went through: the note, and the view should re-list.
    Written(String),
    /// A line for the status row while a long job runs (partial).
    Progress(String),
    /// An export ended (written, or cancelled and removed).
    Exported(String),
    /// The export's file exists: ask, then re-run with `overwrite`.
    ExportExists {
        view: ViewId,
        spec: ExportSpec,
        path: PathBuf,
    },
    /// An Adapt read: the data, or the store's error.
    Adapt {
        tag: AdaptTag,
        result: Result<AdaptData, String>,
    },
}

/// Human size: `512 B`, `1.2 KB`, `3.4 MB`.
pub fn size(n: u64) -> String {
    match n {
        n if n < 1024 => format!("{n} B"),
        n if n < 1024 * 1024 => format!("{:.1} KB", n as f64 / 1024.0),
        n if n < 1024 * 1024 * 1024 => format!("{:.1} MB", n as f64 / 1_048_576.0),
        n => format!("{:.1} GB", n as f64 / 1_073_741_824.0),
    }
}

/// `bytes` as text, when they are (a range cut mid-character still is).
pub fn text_of(bytes: &[u8]) -> Option<&str> {
    match std::str::from_utf8(bytes) {
        Ok(s) => Some(s),
        Err(e) if e.error_len().is_none() => std::str::from_utf8(&bytes[..e.valid_up_to()]).ok(),
        Err(_) => None,
    }
}

/// `TTL` as the list and the detail say it.
pub fn ttl_text(ttl: i64) -> String {
    match ttl {
        -1 => "no ttl".into(),
        -2 => "gone".into(),
        t => format!("ttl {t}s"),
    }
}

/// A DynamoDB item's list row and its search text (every attribute).
pub fn item_row(item: &Value, keys: &[(String, String)]) -> (String, String) {
    (
        dynamo::summary(item, keys),
        dynamo::plain_item(item).to_string().to_ascii_lowercase(),
    )
}

fn rows_of(items: &[Value], keys: &[(String, String)]) -> (Vec<String>, Vec<String>) {
    items.iter().map(|i| item_row(i, keys)).unzip()
}

fn object_meta(m: &ObjectMeta) -> String {
    format!(
        "{} ({} bytes)  {}  modified {}  etag {}",
        size(m.size),
        m.size,
        m.content_type.as_deref().unwrap_or("-"),
        m.modified.as_deref().unwrap_or("-"),
        m.etag.as_deref().unwrap_or("-"),
    )
}

/// An object's body (the bytes read so far) laid out.
fn object_doc(meta: &ObjectMeta, bytes: &[u8]) -> (JsonDoc, bool) {
    let ct = meta.content_type.clone().unwrap_or_default();
    match text_of(bytes) {
        Some(s) => (JsonDoc::build(s, &[("content-type".to_string(), ct)]), true),
        None => {
            // Binary: what it is, and a peek.
            let mut t = format!(
                "binary object, {} ({} bytes), {}\n\nfirst {} bytes:\n",
                size(meta.size),
                meta.size,
                if ct.is_empty() {
                    "no content type"
                } else {
                    &ct
                },
                bytes.len().min(256)
            );
            for (i, chunk) in bytes.chunks(16).take(16).enumerate() {
                let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
                t.push_str(&format!("{:08x}  {}\n", i * 16, hex.join(" ")));
            }
            t.push_str("\ns exports the whole body");
            (JsonDoc::plain(t, "txt"), false)
        }
    }
}

/// Run `job` against `b` with `a`; relative paths resolve in `cwd`.
/// `progress` takes partial outcomes from a long job.
pub async fn execute(
    job: Job,
    b: &Backends,
    a: &Access,
    cwd: &Path,
    progress: &(dyn Fn(Outcome) + Send + Sync),
) -> CloudResult<Outcome> {
    Ok(match job {
        Job::KvScan {
            cursor,
            pattern,
            append,
        } => {
            let mut page = ScanPage {
                cursor,
                keys: Vec::new(),
            };
            for _ in 0..SCAN_CALLS {
                let p = b.kv.scan(a, page.cursor, &pattern, SCAN_COUNT).await?;
                page.keys.extend(p.keys);
                page.cursor = p.cursor;
                if page.cursor == 0 || page.keys.len() >= SCAN_BATCH {
                    break;
                }
            }
            page.keys.sort();
            Outcome::KvScan {
                pattern,
                page,
                append,
            }
        }
        Job::KvMeta { keys } => {
            let mut out = Vec::with_capacity(keys.len());
            for k in keys {
                let t = b.kv.key_type(a, &k).await?;
                let ttl = b.kv.ttl(a, &k).await?;
                out.push((k, t, ttl));
            }
            Outcome::KvMeta(out)
        }
        Job::KvInspect { key } => {
            let typed = valkey::inspect_typed(&*b.kv, a, &key).await?;
            let table = KvTable::from_typed(&typed);
            let doc = match (&table, &typed.shape) {
                (Some(t), _) => t.doc(),
                (None, Shape::Text(s)) => JsonDoc::build(s, &[]),
                (None, Shape::Other(s)) => JsonDoc::plain(s.clone(), "txt"),
                (None, _) => JsonDoc::plain(String::new(), "txt"),
            };
            Outcome::KvDetail {
                typed,
                doc: Arc::new(doc),
                table,
            }
        }
        Job::KvMore { key, at, len } => {
            let (shape, next) = valkey::typed_page(&*b.kv, a, &key, &at, len).await?;
            Outcome::KvMore { key, shape, next }
        }
        Job::KvValueSearch {
            keys,
            query,
            cancel,
            search_id,
        } => {
            let q = query.to_ascii_lowercase();
            let total = keys.len();
            let mut hits = Vec::new();
            let mut checked = 0;
            for k in &keys {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                // A key that went away (or a read that failed) is skipped.
                if let Ok(d) = valkey::inspect(&*b.kv, a, k).await
                    && d.body.to_ascii_lowercase().contains(&q)
                {
                    hits.push(k.clone());
                }
                checked += 1;
                if checked % VALUE_PROGRESS == 0 && checked < total {
                    progress(Outcome::KvValueHits {
                        search_id,
                        checked,
                        total,
                        hits: std::mem::take(&mut hits),
                        done: false,
                        cancelled: false,
                    });
                }
            }
            Outcome::KvValueHits {
                search_id,
                checked,
                total,
                hits,
                done: true,
                cancelled: cancel.load(Ordering::Relaxed),
            }
        }
        Job::S3Buckets => {
            let (buckets, configured) = scoped::list_buckets(b, a).await?;
            Outcome::S3Buckets {
                buckets,
                configured,
            }
        }
        Job::S3List {
            bucket,
            prefix,
            token,
        } => {
            let append = token.is_some();
            let page =
                b.s3.list(a, &bucket, &prefix, Some("/"), token.as_deref())
                    .await
                    .map_err(|e| scoped::hint(e, "s3:ListBucket", &bucket))?;
            Outcome::S3List {
                bucket,
                prefix,
                page,
                append,
            }
        }
        Job::S3Open { bucket, key } => {
            let object = || format!("s3://{bucket}/{key}");
            let meta =
                b.s3.head(a, &bucket, &key)
                    .await
                    .map_err(|e| scoped::hint(e, "s3:GetObject", &object()))?;
            let want = meta.size.min(PREVIEW_BYTES);
            let body = if want > 0 {
                b.s3.get_range(a, &bucket, &key, 0, want)
                    .await
                    .map_err(|e| scoped::hint(e, "s3:GetObject", &object()))?
            } else {
                Vec::new()
            };
            let (doc, text) = object_doc(&meta, &body);
            let read = body.len() as u64;
            let ranged = (text && read < meta.size).then(|| Ranged {
                bucket: bucket.clone(),
                key: key.clone(),
                read,
                size: meta.size,
                bytes: Arc::new(body),
                content_type: meta.content_type.clone(),
            });
            Outcome::S3Object {
                bucket,
                key,
                meta: object_meta(&meta),
                doc: Arc::new(doc),
                ranged,
            }
        }
        Job::S3Range(r) => {
            if r.read >= DETAIL_MAX {
                return Err(format!(
                    "the detail reads at most {}: s exports the whole object",
                    size(DETAIL_MAX)
                ));
            }
            let want = PREVIEW_BYTES.min(r.size - r.read);
            let chunk = b.s3.get_range(a, &r.bucket, &r.key, r.read, want).await?;
            let mut bytes = Vec::with_capacity(r.bytes.len() + chunk.len());
            bytes.extend_from_slice(&r.bytes);
            bytes.extend_from_slice(&chunk);
            let meta = ObjectMeta {
                size: r.size,
                content_type: r.content_type.clone(),
                ..ObjectMeta::default()
            };
            let (doc, _) = object_doc(&meta, &bytes);
            let read = bytes.len() as u64;
            let more = read < r.size && !chunk.is_empty();
            Outcome::S3Object {
                bucket: r.bucket.clone(),
                key: r.key.clone(),
                meta: String::new(),
                doc: Arc::new(doc),
                ranged: Some(Ranged {
                    read: if more { read } else { r.size },
                    bytes: Arc::new(bytes),
                    ..r
                }),
            }
        }
        Job::S3Put { bucket, key, path } => {
            let full = if path.is_absolute() {
                path.clone()
            } else {
                cwd.join(&path)
            };
            let meta = tokio::fs::metadata(&full)
                .await
                .map_err(|e| format!("{}: {e}", full.display()))?;
            if meta.len() as usize > s3::PUT_LIMIT {
                return Err(format!(
                    "{}: {} is over the {} put limit",
                    full.display(),
                    size(meta.len()),
                    size(s3::PUT_LIMIT as u64)
                ));
            }
            let body = tokio::fs::read(&full)
                .await
                .map_err(|e| format!("{}: {e}", full.display()))?;
            let n = body.len() as u64;
            b.s3.put(a, &bucket, &key, body).await?;
            Outcome::Written(format!("put s3://{bucket}/{key} ({})", size(n)))
        }
        Job::S3Delete { bucket, key } => {
            b.s3.delete(a, &bucket, &key).await?;
            Outcome::Written(format!("deleted s3://{bucket}/{key}"))
        }
        Job::DdbTables => {
            let (page, configured) = scoped::list_tables(b, a).await?;
            Outcome::DdbTables { page, configured }
        }
        Job::DdbOpen { table } => {
            // A scoped role may Scan a table it may not describe: a
            // refused DescribeTable leaves the key schema unknown and the
            // scan goes on; any other failure stops here.
            let desc = match b.ddb.describe(a, &table).await {
                Ok(d) => d,
                Err(e) if scoped::is_access_denied(&e) => TableDesc {
                    name: table.clone(),
                    status: "?".into(),
                    item_count: None,
                    keys: Vec::new(),
                    raw: serde_json::json!({
                        "TableName": table,
                        "DescribeTable": scoped::hint(e, "dynamodb:DescribeTable", &table),
                    }),
                    ..TableDesc::default()
                },
                Err(e) => return Err(e),
            };
            let page = batch(b, a, &table, &ItemSource::default(), None)
                .await
                .map_err(|e| scoped::hint(e, "dynamodb:Scan", &table))?;
            let (rows, hay) = rows_of(&page.items, &desc.keys);
            Outcome::DdbTable {
                desc,
                page,
                rows,
                hay,
            }
        }
        Job::DdbItems {
            table,
            keys,
            source,
            start,
        } => {
            let append = start.is_some();
            let perm = match source {
                ItemSource::Query(_) => "dynamodb:Query",
                ItemSource::Scan(_) => "dynamodb:Scan",
            };
            let page = batch(b, a, &table, &source, start)
                .await
                .map_err(|e| scoped::hint(e, perm, &table))?;
            let (rows, hay) = rows_of(&page.items, &keys);
            Outcome::DdbItems {
                table,
                source,
                page,
                rows,
                hay,
                append,
            }
        }
        Job::DdbPut { table, item } => {
            b.ddb.put_item(a, &table, &item).await?;
            Outcome::Written(format!("put an item into {table}"))
        }
        Job::DdbDelete { table, key } => {
            b.ddb.delete_item(a, &table, &key).await?;
            Outcome::Written(format!("deleted an item from {table}"))
        }
        Job::Adapt { tag, work } => Outcome::Adapt {
            tag,
            result: adapt_work(b, a, work).await,
        },
        Job::Export {
            view,
            spec,
            path,
            overwrite,
            cancel,
        } => match export::run(&spec, b, a, &path, overwrite, &cancel, progress).await? {
            Some(msg) => Outcome::Exported(msg),
            None => Outcome::ExportExists { view, spec, path },
        },
    })
}

/// Run an Adapt read; its error is the answer, not the job's.
async fn adapt_work(b: &Backends, a: &Access, work: AdaptWork) -> CloudResult<AdaptData> {
    let text = |v: Vec<u8>| String::from_utf8_lossy(&v).into_owned();
    Ok(match work {
        AdaptWork::Query {
            table,
            specs,
            pages,
        } => {
            let mut out = Vec::with_capacity(specs.len());
            for q in &specs {
                let mut items = Vec::new();
                let mut start: Option<Value> = None;
                for _ in 0..pages.max(1) {
                    let p = b
                        .ddb
                        .query(a, &table, q, q.limit, start.as_ref())
                        .await
                        .map_err(|e| scoped::hint(e, "dynamodb:Query", &table))?;
                    items.extend(p.items.iter().map(dynamo::plain_item));
                    start = p.next;
                    if start.is_none() {
                        break;
                    }
                }
                out.push(items);
            }
            AdaptData::Items(out)
        }
        AdaptWork::Scan { pattern } => {
            let mut keys = Vec::new();
            let mut cursor = 0;
            for _ in 0..SCAN_CALLS * 50 {
                let p = b.kv.scan(a, cursor, &pattern, SCAN_COUNT).await?;
                keys.extend(p.keys);
                cursor = p.cursor;
                if cursor == 0 {
                    break;
                }
            }
            keys.sort();
            keys.dedup();
            AdaptData::Keys(keys)
        }
        AdaptWork::Hash { key } => {
            let pairs = b.kv.hgetall(a, &key).await?;
            AdaptData::Hash(
                (!pairs.is_empty())
                    .then(|| pairs.into_iter().map(|(f, v)| (text(f), text(v))).collect()),
            )
        }
        AdaptWork::Field { keys, field } => {
            let mut out = Vec::with_capacity(keys.len());
            for k in &keys {
                out.push(b.kv.hget(a, k, &field).await?.map(text));
            }
            AdaptData::Fields(out)
        }
    })
}

/// One "page" of the middle pane: scan pages until [`ITEMS_BATCH`] items
/// (or the end), through the source's filter; a query is one request of
/// its own `Limit` (`n` asks for the next).
async fn batch(
    b: &Backends,
    a: &Access,
    table: &str,
    source: &ItemSource,
    mut start: Option<Value>,
) -> CloudResult<ItemsPage> {
    let filter = match source {
        ItemSource::Query(q) => return b.ddb.query(a, table, q, q.limit, start.as_ref()).await,
        ItemSource::Scan(f) => f.as_deref(),
    };
    let mut out = ItemsPage::default();
    for _ in 0..ITEMS_CALLS {
        let p = b
            .ddb
            .scan(a, table, filter, ITEMS_PAGE, start.as_ref())
            .await?;
        out.count += p.count;
        out.scanned += p.scanned;
        out.items.extend(p.items);
        start = p.next;
        if start.is_none() || out.items.len() >= ITEMS_BATCH {
            break;
        }
    }
    out.next = start;
    Ok(out)
}
