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
use crate::hub::Listed;
use crate::lambda::{self, FunctionInfo, FunctionSummary, LogTail};
use crate::s3::{self, Bucket, ListPage, ObjectMeta};
use crate::scoped;
use crate::valkey::{self, PageAt, ScanCursor, ScanPage, Shape, Typed};
use crate::vault::{SecretData, VaultConfig, VaultError};

/// Which of the six views.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ViewId {
    Valkey,
    S3,
    Dynamo,
    /// HashiCorp Vault KV v2 over AWS IAM auth (`views/vault.rs`).
    Vault,
    /// Lambda functions, read-only (`views/lambda.rs`).
    Lambda,
    /// One provider joined from its Valkey hash (`views/adapt.rs`).
    Adapt,
}

impl ViewId {
    /// All six: `1` .. `5`, then Adapt (no digit; opened by `A`).
    pub const ALL: [ViewId; 6] = [
        ViewId::Valkey,
        ViewId::S3,
        ViewId::Dynamo,
        ViewId::Vault,
        ViewId::Lambda,
        ViewId::Adapt,
    ];

    /// The views with a digit (`1` .. `5`), in order.
    pub const DIGITS: usize = 5;

    /// Position in [`ViewId::ALL`].
    pub fn index(self) -> usize {
        match self {
            ViewId::Valkey => 0,
            ViewId::S3 => 1,
            ViewId::Dynamo => 2,
            ViewId::Vault => 3,
            ViewId::Lambda => 4,
            ViewId::Adapt => 5,
        }
    }

    /// The strip label.
    pub fn label(self) -> &'static str {
        match self {
            ViewId::Valkey => "Valkey",
            ViewId::S3 => "S3",
            ViewId::Dynamo => "DynamoDB",
            ViewId::Vault => "Vault",
            ViewId::Lambda => "Lambda",
            ViewId::Adapt => "Adapt",
        }
    }
}

/// What a Lambda job reads (`name`: a function name or ARN).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LambdaWork {
    /// The function list (`LAMBDA_FUNCTIONS`, else `ListFunctions`).
    List,
    /// `GetFunction`: the configuration, the code, the tags.
    Function { name: String },
    /// `ListVersionsByFunction`, every page.
    Versions { name: String },
    /// `ListAliases`, every page.
    Aliases { name: String },
    /// `GetPolicy`.
    Policy { name: String },
    /// The last `lines` log lines (`FilterLogEvents`).
    Logs { name: String, lines: usize },
}

/// A Lambda job's answer.
#[derive(Clone, Debug)]
pub enum LambdaData {
    Functions {
        list: Vec<FunctionSummary>,
        configured: bool,
    },
    Function(Box<FunctionInfo>),
    Versions(Vec<Value>),
    Aliases(Vec<Value>),
    /// `None`: no resource policy.
    Policy(Option<Value>),
    Logs(LogTail),
}

/// What a Vault job reads (KV v2 paths are relative to the KV mount).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VaultWork {
    /// The token (a login when none is held; `fresh`: a new one), then
    /// `LIST <kv>/metadata/` - the top level, which may be refused.
    Top { fresh: bool },
    /// `LIST <kv>/metadata/<path>` (`path` ends `/`).
    List { path: String },
    /// `GET <kv>/data/<path>` (`version`: an older one) and `GET
    /// <kv>/metadata/<path>`, together.
    Secret { path: String, version: Option<u64> },
}

/// A Vault job's answer.
#[derive(Clone, Debug)]
pub enum VaultData {
    /// The lease left on the token, and the top level (or why not).
    Top {
        lease: Option<std::time::Duration>,
        list: Result<Vec<String>, VaultError>,
    },
    /// A folder's names (folders end `/`).
    Keys(Vec<String>),
    /// A secret version and its metadata (or why not: a policy may grant
    /// the data and not the metadata).
    Secret {
        data: SecretData,
        meta: Result<Value, VaultError>,
    },
}

/// What an Adapt job's answer is for (the view merges it by this).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdaptTag {
    /// `A` (or `R`) on a Valkey key: its hash, read to find
    /// `metadata.provider_id` (`request`: a newer `A` drops an older one).
    /// `conn`: the Valkey connection it is read over, filled by the tab
    /// when the job runs (the Adapt header names it).
    Open {
        key: String,
        request: u64,
        conn: String,
    },
    /// The DynamoDB table list (`scoped::named_tables`, else `ListTables`),
    /// for discovering the stores by suffix.
    Tables,
    /// A store's answer for the open provider (`generation`: the open).
    Part { generation: u64, part: AdaptPart },
}

/// A store read for the open provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdaptPart {
    /// The provider store by primary key (every version).
    Versions,
    /// The RBAC record (`GetItem`).
    Rbac,
    /// The install index, newest first.
    Installs,
    /// The runtime registry by primary key.
    Runtime,
    /// The install records the registry names (`GetItem` each).
    RuntimeInstalls(Vec<String>),
    /// User records (`GetItem` each).
    Users(Vec<String>),
}

/// What an Adapt job reads. Every DynamoDB read is a `Query` or a
/// `GetItem` by key - never a `Scan`.
#[derive(Clone, Debug)]
pub enum AdaptWork {
    /// `specs` on `table`, each up to `pages` pages.
    Query {
        table: String,
        specs: Vec<QuerySpec>,
        pages: usize,
    },
    /// `GetItem` per key (DynamoDB-JSON key objects) on `table`.
    Get { table: String, keys: Vec<Value> },
    /// The table list ([`scoped::list_tables`]).
    Tables,
    /// `HGETALL key` (empty = no such key).
    Hash { key: String },
}

impl AdaptWork {
    /// Does it talk to Valkey rather than DynamoDB?
    pub fn valkey(&self) -> bool {
        matches!(self, AdaptWork::Hash { .. })
    }
}

/// An Adapt job's answer.
#[derive(Clone, Debug)]
pub enum AdaptData {
    /// Plain-JSON items per spec, in spec order.
    Items(Vec<Vec<Value>>),
    /// One plain item (or none) per key asked.
    Got(Vec<Option<Value>>),
    Tables(Vec<String>),
    /// The hash's `(field, value)`s; `None` = no such key.
    Hash(Option<Vec<(String, String)>>),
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
        cursor: ScanCursor,
        pattern: String,
        append: bool,
    },
    /// The Valkey view's sample: one `SCAN 0 MATCH * COUNT` [`SCAN_COUNT`]
    /// page (on a cluster the first primary with a key), never more -
    /// enough keys to draw the namespace tree. `pick`: the connect's,
    /// whose merge lists the first group.
    KvDiscover {
        pick: bool,
    },
    /// `TYPE` + `TTL` of a screenful of listed keys (the middle pane's
    /// badges): one pipeline (`valkey::meta_batch`). Skipped when
    /// `cancel` is set before it runs (a detail was asked meanwhile).
    KvMeta {
        keys: Vec<String>,
        cancel: Arc<AtomicBool>,
    },
    /// The key's value, typed (`valkey::inspect_typed`); `request`: an
    /// answer for an older one is dropped.
    KvInspect {
        key: String,
        request: u64,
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
    /// A Vault read (`request`: the view drops an answer it no longer
    /// waits for). Its failure is in the outcome, never the job's error.
    Vault {
        request: u64,
        work: VaultWork,
    },
    /// A Lambda / Logs read (`request`: as Vault's). Its failure is in
    /// the outcome: one section refused never blocks the others.
    Lambda {
        request: u64,
        work: LambdaWork,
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
            | Job::KvDiscover { .. }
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
            Job::Vault { .. } => ViewId::Vault,
            Job::Lambda { .. } => ViewId::Lambda,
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
            Job::KvScan { .. }
                | Job::KvDiscover { .. }
                | Job::S3List { .. }
                | Job::DdbOpen { .. }
                | Job::DdbItems { .. }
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

    /// An Adapt job that reads Valkey (it runs against the Valkey
    /// view's connection).
    pub fn adapt_valkey(&self) -> bool {
        matches!(self, Job::Adapt { work, .. } if work.valkey())
    }

    /// Name the Valkey connection an Adapt open reads its hash over
    /// (`AdaptTag::Open::conn`); any other job is left as it is.
    pub fn set_adapt_conn(&mut self, name: &str) {
        if let Job::Adapt {
            tag: AdaptTag::Open { conn, .. },
            ..
        } = self
        {
            *conn = name.to_string();
        }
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
    /// [`Job::KvDiscover`]'s one page.
    KvDiscover { page: ScanPage, pick: bool },
    /// `(key, type, ttl)` per key read, and the keys of a batch that was
    /// cancelled before it ran (asked again when shown).
    KvMeta {
        meta: Vec<(String, String, i64)>,
        skipped: Vec<String>,
    },
    /// A key read typed: the facts, its doc laid out, and the table of a
    /// collection.
    KvDetail {
        request: u64,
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
    /// (`S3_BUCKETS`, else `AWS_S3_BUCKET_PREFIXES`: never listed).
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
    /// (`DYNAMODB_TABLES`, else `AWS_DYNAMODB_TABLES`: never listed).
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
    /// A Vault read: the data, or Vault's error.
    Vault {
        request: u64,
        work: VaultWork,
        result: Result<VaultData, VaultError>,
    },
    /// A Lambda read: the data, or the call's error line.
    Lambda {
        request: u64,
        work: LambdaWork,
        result: Result<LambdaData, String>,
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
                note: None,
            };
            for _ in 0..SCAN_CALLS {
                let p = b.kv.scan(a, page.cursor, &pattern, SCAN_COUNT).await?;
                page.keys.extend(p.keys);
                page.cursor = p.cursor;
                page.note = page.note.or(p.note);
                if !page.cursor.more() || page.keys.len() >= SCAN_BATCH {
                    break;
                }
            }
            // A cluster's primaries are listed one after another; a key
            // seen on two of them (a slot moving) is one row.
            page.keys.sort();
            page.keys.dedup();
            Outcome::KvScan {
                pattern,
                page,
                append,
            }
        }
        Job::KvDiscover { pick } => {
            let mut page = b.kv.scan(a, ScanCursor::START, "*", SCAN_COUNT).await?;
            page.keys.sort();
            page.keys.dedup();
            Outcome::KvDiscover { page, pick }
        }
        Job::KvMeta { keys, cancel } => {
            if cancel.load(Ordering::Relaxed) {
                Outcome::KvMeta {
                    meta: Vec::new(),
                    skipped: keys,
                }
            } else {
                Outcome::KvMeta {
                    meta: valkey::meta_batch(&*b.kv, a, &keys).await?,
                    skipped: Vec::new(),
                }
            }
        }
        Job::KvInspect { key, request } => {
            let typed = valkey::inspect_typed(&*b.kv, a, &key).await?;
            let table = KvTable::from_typed(&typed);
            let doc = match (&table, &typed.shape) {
                (Some(t), _) => t.doc(),
                (None, Shape::Text(s)) => JsonDoc::build(s, &[]),
                (None, Shape::Other(s)) => JsonDoc::plain(s.clone(), "txt"),
                (None, _) => JsonDoc::plain(String::new(), "txt"),
            };
            Outcome::KvDetail {
                request,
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
            let (buckets, configured) = cached_buckets(b, a).await?;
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
            let (names, configured) = cached_tables(b, a).await?;
            Outcome::DdbTables {
                page: TablesPage { names, next: None },
                configured,
            }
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
        Job::Vault { request, work } => Outcome::Vault {
            request,
            work: work.clone(),
            result: vault_work(b, a, work).await,
        },
        Job::Lambda { request, work } => Outcome::Lambda {
            request,
            work: work.clone(),
            result: lambda_work(b, a, work).await,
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

/// The bucket list for `a`'s profile, from the shared list cache when it
/// holds a fresh one (`R` invalidates; [`crate::hub::LIST_TTL`]).
async fn cached_buckets(b: &Backends, a: &Access) -> CloudResult<(Vec<Bucket>, bool)> {
    let region = a.region_for("s3").to_string();
    if let Some(Listed::Buckets(v, c)) = b.lists.get(&a.env, &region, "s3") {
        return Ok((v, c));
    }
    let (v, c) = scoped::list_buckets(b, a).await?;
    b.lists
        .put(&a.env, &region, "s3", Listed::Buckets(v.clone(), c));
    Ok((v, c))
}

/// The table list for `a`'s profile, from the shared list cache when it
/// holds a fresh one (the DynamoDB view and the Adapt discovery).
async fn cached_tables(b: &Backends, a: &Access) -> CloudResult<(Vec<String>, bool)> {
    let region = a.region_for("dynamodb").to_string();
    if let Some(Listed::Tables(v, c)) = b.lists.get(&a.env, &region, "dynamodb") {
        return Ok((v, c));
    }
    let (page, c) = scoped::list_tables(b, a).await?;
    b.lists.put(
        &a.env,
        &region,
        "dynamodb",
        Listed::Tables(page.names.clone(), c),
    );
    Ok((page.names, c))
}

/// The function list for `a`'s profile, from the shared list cache when
/// it holds a fresh one (`R` on the list invalidates).
async fn cached_functions(b: &Backends, a: &Access) -> CloudResult<(Vec<FunctionSummary>, bool)> {
    let region = a.region_for("lambda").to_string();
    if let Some(Listed::Functions(v, c)) = b.lists.get(&a.env, &region, "lambda") {
        return Ok((v, c));
    }
    let (v, c) = lambda::list_functions(b, a).await?;
    b.lists
        .put(&a.env, &region, "lambda", Listed::Functions(v.clone(), c));
    Ok((v, c))
}

/// Run a Lambda read; its error is the answer, not the job's.
async fn lambda_work(b: &Backends, a: &Access, work: LambdaWork) -> Result<LambdaData, String> {
    let api = &*b.lambda;
    Ok(match work {
        LambdaWork::List => {
            let (list, configured) = cached_functions(b, a).await?;
            LambdaData::Functions { list, configured }
        }
        LambdaWork::Function { name } => LambdaData::Function(Box::new(
            api.get_function(a, &name)
                .await
                .map_err(|e| scoped::hint(e, "lambda:GetFunction", &name))?,
        )),
        LambdaWork::Versions { name } => LambdaData::Versions(
            lambda::all_pages(api, a, &name, true)
                .await
                .map_err(|e| scoped::hint(e, "lambda:ListVersionsByFunction", &name))?,
        ),
        LambdaWork::Aliases { name } => LambdaData::Aliases(
            lambda::all_pages(api, a, &name, false)
                .await
                .map_err(|e| scoped::hint(e, "lambda:ListAliases", &name))?,
        ),
        LambdaWork::Policy { name } => LambdaData::Policy(api.get_policy(a, &name).await?),
        LambdaWork::Logs { name, lines } => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            LambdaData::Logs(lambda::recent_logs(api, a, &name, lines, now).await?)
        }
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
        AdaptWork::Get { table, keys } => {
            let mut out = Vec::with_capacity(keys.len());
            for k in &keys {
                let item = b
                    .ddb
                    .get_item(a, &table, k)
                    .await
                    .map_err(|e| scoped::hint(e, "dynamodb:GetItem", &table))?;
                out.push(item.as_ref().map(dynamo::plain_item));
            }
            AdaptData::Got(out)
        }
        AdaptWork::Tables => AdaptData::Tables(cached_tables(b, a).await?.0),
        AdaptWork::Hash { key } => {
            let pairs = b.kv.hgetall(a, &key).await?;
            AdaptData::Hash(
                (!pairs.is_empty())
                    .then(|| pairs.into_iter().map(|(f, v)| (text(f), text(v))).collect()),
            )
        }
    })
}

/// Run a Vault read against the hub's token cache; its error is the
/// answer, not the job's.
async fn vault_work(b: &Backends, a: &Access, work: VaultWork) -> Result<VaultData, VaultError> {
    let cfg = match VaultConfig::from_env(&a.env) {
        Some(Ok(c)) => c,
        Some(Err(e)) => return Err(VaultError::plain(e)),
        None => return Err(VaultError::plain("VAULT_ADDRESS is not set in the profile")),
    };
    let v = &b.vault;
    Ok(match work {
        VaultWork::Top { fresh } => {
            let t = v.token(&cfg, a, fresh).await?;
            let lease = t.left(v.now());
            VaultData::Top {
                lease,
                list: v.list(&cfg, a, "").await,
            }
        }
        VaultWork::List { path } => VaultData::Keys(v.list(&cfg, a, &path).await?),
        VaultWork::Secret { path, version } => {
            let (data, meta) =
                tokio::join!(v.read(&cfg, a, &path, version), v.metadata(&cfg, a, &path));
            VaultData::Secret { data: data?, meta }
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
