//! Work the views ask for, run on the shared runtime: [`Job`] in,
//! [`Outcome`] out (through the tab's channel, merged in `poll`).

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::Backends;
use crate::auth::CloudEnv;
use crate::aws::{Access, CloudResult};
use crate::dynamo::{self, ItemsPage, TableDesc, TablesPage};
use crate::s3::{self, Bucket, ListPage};
use crate::valkey::{self, KeyDetail, ScanPage};

/// Which of the three views.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ViewId {
    Valkey,
    S3,
    Dynamo,
}

impl ViewId {
    /// All three, in `1` / `2` / `3` order.
    pub const ALL: [ViewId; 3] = [ViewId::Valkey, ViewId::S3, ViewId::Dynamo];

    /// Position in [`ViewId::ALL`].
    pub fn index(self) -> usize {
        match self {
            ViewId::Valkey => 0,
            ViewId::S3 => 1,
            ViewId::Dynamo => 2,
        }
    }

    /// The strip label.
    pub fn label(self) -> &'static str {
        match self {
            ViewId::Valkey => "Valkey",
            ViewId::S3 => "S3",
            ViewId::Dynamo => "DynamoDB",
        }
    }
}

/// Keys per `SCAN` call, and the calls one job makes at most.
pub const SCAN_COUNT: u32 = 1000;
const SCAN_CALLS: usize = 20;
/// A job stops scanning once it has this many keys (`m` for more).
pub const SCAN_BATCH: usize = 1000;
/// Items per DynamoDB page.
pub const ITEMS_PAGE: u32 = 100;
/// The S3 preview reads at most this much of an object (the view is
/// windowed either way; this bounds the transfer).
pub const PREVIEW_BYTES: u64 = 1024 * 1024;

/// One unit of work.
#[derive(Clone, Debug)]
pub enum Job {
    KvScan {
        cursor: u64,
        pattern: String,
        append: bool,
    },
    KvInspect {
        key: String,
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
    DdbMore {
        table: String,
        keys: Vec<(String, String)>,
        start: Value,
    },
    DdbPut {
        table: String,
        item: Value,
    },
    DdbDelete {
        table: String,
        key: Value,
    },
}

impl Job {
    /// The view the result belongs to.
    pub fn view(&self) -> ViewId {
        match self {
            Job::KvScan { .. } | Job::KvInspect { .. } => ViewId::Valkey,
            Job::S3Buckets
            | Job::S3List { .. }
            | Job::S3Open { .. }
            | Job::S3Put { .. }
            | Job::S3Delete { .. } => ViewId::S3,
            _ => ViewId::Dynamo,
        }
    }

    /// Does it write?
    pub fn is_write(&self) -> bool {
        matches!(
            self,
            Job::S3Put { .. } | Job::S3Delete { .. } | Job::DdbPut { .. } | Job::DdbDelete { .. }
        )
    }

    /// Does it need AWS credentials (fetched before the call)?
    pub fn needs_creds(&self, env: &CloudEnv) -> bool {
        match self.view() {
            ViewId::Valkey => valkey::needs_creds(env),
            _ => true,
        }
    }
}

/// A finished job.
#[derive(Clone, Debug)]
pub enum Outcome {
    KvScan {
        pattern: String,
        page: ScanPage,
        append: bool,
    },
    KvDetail(KeyDetail),
    S3Buckets(Vec<Bucket>),
    S3List {
        bucket: String,
        prefix: String,
        page: ListPage,
        append: bool,
    },
    S3Object {
        bucket: String,
        key: String,
        text: String,
    },
    DdbTables(TablesPage),
    DdbTable {
        desc: TableDesc,
        page: ItemsPage,
        rows: Vec<String>,
    },
    DdbMore {
        table: String,
        page: ItemsPage,
        rows: Vec<String>,
    },
    /// A write went through: the note, and the view should re-list.
    Written(String),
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

/// Pretty JSON when `text` is JSON, else `text`.
fn pretty(text: &str) -> String {
    match serde_json::from_str::<Value>(text) {
        Ok(v) if v.is_object() || v.is_array() => {
            serde_json::to_string_pretty(&v).unwrap_or_else(|_| text.to_string())
        }
        _ => text.to_string(),
    }
}

/// Run `job` against `b` with `a`; relative paths resolve in `cwd`.
pub async fn execute(job: Job, b: &Backends, a: &Access, cwd: &Path) -> CloudResult<Outcome> {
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
        Job::KvInspect { key } => {
            let mut d = valkey::inspect(&*b.kv, a, &key).await?;
            if d.kind == "string" {
                d.body = pretty(&d.body);
            }
            Outcome::KvDetail(d)
        }
        Job::S3Buckets => Outcome::S3Buckets(b.s3.list_buckets(a).await?),
        Job::S3List {
            bucket,
            prefix,
            token,
        } => {
            let append = token.is_some();
            let page =
                b.s3.list(a, &bucket, &prefix, Some("/"), token.as_deref())
                    .await?;
            Outcome::S3List {
                bucket,
                prefix,
                page,
                append,
            }
        }
        Job::S3Open { bucket, key } => {
            let meta = b.s3.head(a, &bucket, &key).await?;
            let want = meta.size.min(PREVIEW_BYTES);
            let body = if want > 0 {
                b.s3.get_range(a, &bucket, &key, 0, want).await?
            } else {
                Vec::new()
            };
            let mut text = format!(
                "size: {} ({} bytes)\ntype: {}\nmodified: {}\netag: {}\n",
                size(meta.size),
                meta.size,
                meta.content_type.as_deref().unwrap_or("-"),
                meta.modified.as_deref().unwrap_or("-"),
                meta.etag.as_deref().unwrap_or("-"),
            );
            if meta.size > PREVIEW_BYTES {
                text.push_str(&format!(
                    "showing the first {} of {}\n",
                    size(PREVIEW_BYTES),
                    size(meta.size)
                ));
            }
            text.push('\n');
            // A range cut mid-character is still text.
            let utf8 = match std::str::from_utf8(&body) {
                Ok(s) => Some(s),
                Err(e) if e.error_len().is_none() => {
                    std::str::from_utf8(&body[..e.valid_up_to()]).ok()
                }
                Err(_) => None,
            };
            match utf8 {
                Some(s) => text.push_str(&pretty(s)),
                None => {
                    // Binary: a hex dump of the first 4 KB.
                    text.push_str(&format!("(binary, {} bytes read)\n", body.len()));
                    for (i, chunk) in body.chunks(16).take(256).enumerate() {
                        let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
                        text.push_str(&format!("{:08x}  {}\n", i * 16, hex.join(" ")));
                    }
                }
            }
            Outcome::S3Object { bucket, key, text }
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
            let mut all = TablesPage::default();
            let mut start: Option<String> = None;
            for _ in 0..20 {
                let p = b.ddb.list_tables(a, start.as_deref()).await?;
                all.names.extend(p.names);
                start = p.next;
                if start.is_none() {
                    break;
                }
            }
            all.next = start;
            Outcome::DdbTables(all)
        }
        Job::DdbOpen { table } => {
            let desc = b.ddb.describe(a, &table).await?;
            let page = b.ddb.scan(a, &table, ITEMS_PAGE, None).await?;
            let rows = page
                .items
                .iter()
                .map(|i| dynamo::summary(i, &desc.keys))
                .collect();
            Outcome::DdbTable { desc, page, rows }
        }
        Job::DdbMore { table, keys, start } => {
            let page = b.ddb.scan(a, &table, ITEMS_PAGE, Some(&start)).await?;
            let rows = page
                .items
                .iter()
                .map(|i| dynamo::summary(i, &keys))
                .collect();
            Outcome::DdbMore { table, page, rows }
        }
        Job::DdbPut { table, item } => {
            b.ddb.put_item(a, &table, &item).await?;
            Outcome::Written(format!("put an item into {table}"))
        }
        Job::DdbDelete { table, key } => {
            b.ddb.delete_item(a, &table, &key).await?;
            Outcome::Written(format!("deleted an item from {table}"))
        }
    })
}
