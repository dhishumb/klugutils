//! S3: buckets, then a bucket's prefixes (`dir/`) and objects under the
//! current prefix; `Enter` descends or opens, `h` goes up. The detail
//! is an object's metadata and the first MB of its body.

use kludge_tab_api::Form;

use super::{Act, Base, Focus, FormKind, View, listed};
use crate::jobs::{self, Job, Outcome, ViewId};
use crate::s3::{Bucket, ListPage};
use crate::window::Detail;

/// One row under a prefix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Prefix(String),
    Object { key: String, size: u64 },
}

/// Where the list is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Level {
    #[default]
    Buckets,
    Objects {
        bucket: String,
        prefix: String,
    },
}

/// The S3 view.
#[derive(Debug, Default)]
pub struct S3View {
    pub base: Base,
    pub level: Level,
    pub buckets: Vec<Bucket>,
    pub entries: Vec<Entry>,
    /// The continuation token for `m`.
    pub next: Option<String>,
    open_key: Option<(String, String)>,
}

impl S3View {
    fn rows_for(page: &ListPage, prefix: &str) -> (Vec<Entry>, Vec<String>) {
        let mut entries = Vec::new();
        let mut rows = Vec::new();
        for p in &page.prefixes {
            entries.push(Entry::Prefix(p.clone()));
            rows.push(p.strip_prefix(prefix).unwrap_or(p).to_string());
        }
        for o in &page.objects {
            // The prefix's own placeholder object (`dir/`).
            if o.key == prefix {
                continue;
            }
            entries.push(Entry::Object {
                key: o.key.clone(),
                size: o.size,
            });
            let name = o.key.strip_prefix(prefix).unwrap_or(&o.key);
            rows.push(format!("{name:<40} {:>10}", jobs::size(o.size)));
        }
        (entries, rows)
    }

    fn list(&self, token: Option<String>) -> Job {
        match &self.level {
            Level::Buckets => Job::S3Buckets,
            Level::Objects { bucket, prefix } => Job::S3List {
                bucket: bucket.clone(),
                prefix: prefix.clone(),
                token,
            },
        }
    }

    fn selected(&self) -> Option<&Entry> {
        self.base.pane.selected().and_then(|i| self.entries.get(i))
    }

    fn goto(&mut self, level: Level) -> Act {
        self.level = level;
        self.entries.clear();
        self.next = None;
        self.base.pane.set_rows(Vec::new(), false);
        self.base.pane.filter.clear();
        self.base.detail = None;
        Act::Run(self.list(None))
    }
}

impl View for S3View {
    fn id(&self) -> ViewId {
        ViewId::S3
    }
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }

    fn initial(&mut self) -> Job {
        self.list(None)
    }

    fn open(&mut self) -> Act {
        let Some(i) = self.base.pane.selected() else {
            return Act::None;
        };
        match &self.level {
            Level::Buckets => {
                let bucket = self.buckets[i].name.clone();
                self.goto(Level::Objects {
                    bucket,
                    prefix: String::new(),
                })
            }
            Level::Objects { bucket, .. } => match self.entries.get(i).cloned() {
                Some(Entry::Prefix(p)) => {
                    let bucket = bucket.clone();
                    self.goto(Level::Objects { bucket, prefix: p })
                }
                Some(Entry::Object { key, .. }) => {
                    let bucket = bucket.clone();
                    self.base.detail = Some(Detail::new(key.clone(), "loading...".into()));
                    self.base.focus = Focus::Detail;
                    self.open_key = Some((bucket.clone(), key.clone()));
                    Act::Run(Job::S3Open { bucket, key })
                }
                None => Act::None,
            },
        }
    }

    fn back(&mut self) -> Act {
        match &self.level {
            Level::Buckets => Act::None,
            Level::Objects { bucket, prefix } if prefix.is_empty() => {
                let _ = bucket;
                self.goto(Level::Buckets)
            }
            Level::Objects { bucket, prefix } => {
                let trimmed = prefix.trim_end_matches('/');
                let up = match trimmed.rfind('/') {
                    Some(i) => trimmed[..=i].to_string(),
                    None => String::new(),
                };
                let bucket = bucket.clone();
                self.goto(Level::Objects { bucket, prefix: up })
            }
        }
    }

    fn refresh(&mut self) -> Act {
        self.next = None;
        Act::Run(self.list(None))
    }

    fn more(&mut self) -> Act {
        match &self.next {
            Some(t) => Act::Run(self.list(Some(t.clone()))),
            None => Act::Note("no more objects".into()),
        }
    }

    fn copy_row(&self) -> Option<String> {
        match (&self.level, self.base.pane.selected()) {
            (Level::Buckets, Some(i)) => self.buckets.get(i).map(|b| b.name.clone()),
            (Level::Objects { bucket, .. }, Some(_)) => self.selected().map(|e| match e {
                Entry::Prefix(p) => format!("s3://{bucket}/{p}"),
                Entry::Object { key, .. } => format!("s3://{bucket}/{key}"),
            }),
            _ => None,
        }
    }

    fn delete(&self) -> Act {
        match (&self.level, self.selected()) {
            (Level::Objects { bucket, .. }, Some(Entry::Object { key, .. })) => Act::Confirm {
                msg: format!("delete s3://{bucket}/{key}?"),
                job: Job::S3Delete {
                    bucket: bucket.clone(),
                    key: key.clone(),
                },
            },
            _ => Act::Note("D deletes an object: open a bucket and pick one".into()),
        }
    }

    fn put(&self) -> Act {
        match &self.level {
            Level::Objects { bucket, prefix } => Act::Form {
                kind: FormKind::S3Put {
                    bucket: bucket.clone(),
                },
                form: Form::new(format!("put a local file into s3://{bucket}/"), "put")
                    .field("file", "")
                    .field("key", prefix),
            },
            Level::Buckets => Act::Note("P puts a file: open a bucket first".into()),
        }
    }

    fn merge(&mut self, o: Outcome) {
        match o {
            Outcome::S3Buckets(b) if self.level == Level::Buckets => {
                let rows = b
                    .iter()
                    .map(|b| format!("{:<40} {}", b.name, b.created.get(..10).unwrap_or("")))
                    .collect();
                self.buckets = b;
                listed(&mut self.base, rows);
            }
            Outcome::S3List {
                bucket,
                prefix,
                page,
                append,
            } if self.level
                == (Level::Objects {
                    bucket: bucket.clone(),
                    prefix: prefix.clone(),
                }) =>
            {
                let (entries, rows) = Self::rows_for(&page, &prefix);
                self.next = page.next;
                if append {
                    self.entries.extend(entries);
                    self.base.pane.extend(rows);
                } else {
                    self.entries = entries;
                    listed(&mut self.base, rows);
                }
            }
            Outcome::S3Object { bucket, key, text }
                if self.open_key.as_ref() == Some(&(bucket.clone(), key.clone())) =>
            {
                self.base.detail = Some(Detail::new(format!("s3://{bucket}/{key}"), text));
            }
            _ => {}
        }
    }

    fn list_title(&self) -> String {
        let more = if self.next.is_some() {
            "+ (m more)"
        } else {
            ""
        };
        match &self.level {
            Level::Buckets => format!("buckets  {}", self.buckets.len()),
            Level::Objects { bucket, prefix } => {
                format!("s3://{bucket}/{prefix}  {}{more}", self.entries.len())
            }
        }
    }

    fn summary(&self) -> String {
        match &self.level {
            Level::Buckets => format!("S3: {} buckets", self.buckets.len()),
            Level::Objects { bucket, prefix } => {
                format!("S3: s3://{bucket}/{prefix}, {} entries", self.entries.len())
            }
        }
    }
}
