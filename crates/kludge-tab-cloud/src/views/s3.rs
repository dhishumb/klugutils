//! S3: buckets on the left; the bucket's prefixes (`dir/`) and objects
//! under the current prefix in the middle (`Enter` descends, `h` /
//! `Backspace` goes up a prefix and, at the bucket's root, to the left
//! pane; the parent's cursor and scroll come back); the object on the
//! right (text and JSON directly, binary as headers and size; the first
//! 1 MB, `m` for the next range).

use kludge_tab_api::Form;

use super::{Act, Base, Focus, FormKind, View, count};
use crate::detail::Detail;
use crate::export::{ExportForm, ExportSpec, Pending, file_name};
use crate::jobs::{self, Job, Outcome, ViewId};
use crate::s3::{Bucket, ListPage};

/// One row under a prefix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Prefix(String),
    Object { key: String, size: u64 },
}

/// The S3 view.
#[derive(Debug, Default)]
pub struct S3View {
    pub base: Base,
    pub buckets: Vec<Bucket>,
    /// The bucket list came from the profile (`S3_BUCKETS`, else
    /// `AWS_S3_BUCKET_PREFIXES`), not `ListBuckets`.
    pub configured: bool,
    /// The bucket the middle pane lists.
    pub bucket: Option<String>,
    pub prefix: String,
    pub entries: Vec<Entry>,
    /// The continuation token for the next page.
    pub next: Option<String>,
    /// Each parent's scroll (`top`) as we descended, innermost last.
    tops: Vec<usize>,
    /// After going up: the prefix to put the cursor back on, and the top.
    reselect: Option<(String, usize)>,
    open_key: Option<(String, String)>,
}

impl S3View {
    fn rows_for(page: &ListPage, prefix: &str) -> (Vec<Entry>, Vec<String>, Vec<String>) {
        let mut entries = Vec::new();
        let mut rows = Vec::new();
        let mut hay = Vec::new();
        for p in &page.prefixes {
            let name = p.strip_prefix(prefix).unwrap_or(p);
            entries.push(Entry::Prefix(p.clone()));
            rows.push(name.to_string());
            hay.push(name.to_ascii_lowercase());
        }
        for o in &page.objects {
            // The prefix's own placeholder object (`dir/`).
            if o.key == prefix {
                continue;
            }
            let name = o.key.strip_prefix(prefix).unwrap_or(&o.key);
            entries.push(Entry::Object {
                key: o.key.clone(),
                size: o.size,
            });
            rows.push(format!("{name:<32} {:>9}", jobs::size(o.size)));
            hay.push(name.to_ascii_lowercase());
        }
        (entries, rows, hay)
    }

    fn list(&self, token: Option<String>) -> Option<Job> {
        Some(Job::S3List {
            bucket: self.bucket.clone()?,
            prefix: self.prefix.clone(),
            token,
        })
    }

    fn selected(&self) -> Option<&Entry> {
        self.base.mid.selected().and_then(|i| self.entries.get(i))
    }

    fn goto(&mut self, bucket: String, prefix: String) -> Act {
        self.bucket = Some(bucket);
        self.prefix = prefix;
        self.entries.clear();
        self.next = None;
        self.base.mid.set_rows(Vec::new(), false);
        self.base.mid.filter.clear();
        self.base.mid.prompt = None;
        self.base.load_all = false;
        self.list(None).map_or(Act::None, Act::Run)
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
        Job::S3Buckets
    }

    fn open_left(&mut self) -> Act {
        let Some(b) = self.base.left.selected().and_then(|i| self.buckets.get(i)) else {
            return Act::None;
        };
        let bucket = b.name.clone();
        self.tops.clear();
        self.reselect = None;
        self.base.focus = Focus::Middle;
        self.goto(bucket, String::new())
    }

    fn open_mid(&mut self) -> Act {
        let Some(bucket) = self.bucket.clone() else {
            return Act::None;
        };
        match self.selected().cloned() {
            Some(Entry::Prefix(p)) => {
                self.tops.push(self.base.mid.top);
                self.reselect = None;
                self.goto(bucket, p)
            }
            Some(Entry::Object { key, .. }) => {
                self.base.detail = Some(Detail::loading(format!("s3://{bucket}/{key}")));
                self.base.focus = Focus::Detail;
                self.open_key = Some((bucket.clone(), key.clone()));
                Act::Run(Job::S3Open { bucket, key })
            }
            None => Act::None,
        }
    }

    fn up_mid(&mut self) -> Option<Act> {
        if self.prefix.is_empty() {
            return None;
        }
        let bucket = self.bucket.clone()?;
        let trimmed = self.prefix.trim_end_matches('/');
        let up = match trimmed.rfind('/') {
            Some(i) => trimmed[..=i].to_string(),
            None => String::new(),
        };
        let child = std::mem::take(&mut self.prefix);
        self.reselect = Some((child, self.tops.pop().unwrap_or(0)));
        Some(self.goto(bucket, up))
    }

    fn refresh(&mut self, f: Focus) -> Act {
        match f {
            Focus::Left => Act::Run(Job::S3Buckets),
            Focus::Detail => match &self.open_key {
                Some((bucket, key)) => Act::Run(Job::S3Open {
                    bucket: bucket.clone(),
                    key: key.clone(),
                }),
                None => Act::None,
            },
            Focus::Middle => {
                self.next = None;
                self.list(None).map_or(Act::None, Act::Run)
            }
        }
    }

    fn next_page(&self) -> Option<Job> {
        let t = self.next.clone()?;
        self.list(Some(t))
    }

    fn copy_row(&self, f: Focus) -> Option<String> {
        match f {
            Focus::Left => self
                .base
                .left
                .selected()
                .and_then(|i| self.buckets.get(i))
                .map(|b| b.name.clone()),
            _ => {
                let bucket = self.bucket.as_ref()?;
                self.selected().map(|e| match e {
                    Entry::Prefix(p) => format!("s3://{bucket}/{p}"),
                    Entry::Object { key, .. } => format!("s3://{bucket}/{key}"),
                })
            }
        }
    }

    fn delete(&self) -> Act {
        match (&self.bucket, self.selected()) {
            (Some(bucket), Some(Entry::Object { key, .. })) => Act::Confirm {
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
        match &self.bucket {
            Some(bucket) => Act::Form {
                kind: FormKind::S3Put {
                    bucket: bucket.clone(),
                },
                form: Form::new(format!("put a local file into s3://{bucket}/"), "put")
                    .field("file", "")
                    .field("key", &self.prefix),
            },
            None => Act::Note("P puts a file: open a bucket first".into()),
        }
    }

    fn export(&self, f: Focus) -> Act {
        match f {
            Focus::Detail => match &self.open_key {
                Some((bucket, key)) => {
                    let name = key.rsplit('/').next().unwrap_or(key);
                    Act::Export(ExportForm::new(
                        format!("export s3://{bucket}/{key} (the whole body)"),
                        &file_name(name),
                        Pending::Fixed(ExportSpec::S3Object {
                            bucket: bucket.clone(),
                            key: key.clone(),
                        }),
                    ))
                }
                None => Act::None,
            },
            Focus::Middle => match &self.bucket {
                Some(bucket) => Act::Export(ExportForm::new(
                    format!("export the listing of s3://{bucket}/{} as CSV", self.prefix),
                    &format!("{}.csv", file_name(&format!("{bucket}/{}", self.prefix))),
                    Pending::Fixed(ExportSpec::S3Listing {
                        bucket: bucket.clone(),
                        prefix: self.prefix.clone(),
                        filter: self.base.mid.filter.clone(),
                    }),
                )),
                None => Act::Note("s exports a listing: open a bucket first".into()),
            },
            Focus::Left => {
                Act::Note("s exports a prefix listing (middle) or an object (detail)".into())
            }
        }
    }

    fn merge(&mut self, o: Outcome) -> Act {
        match o {
            Outcome::S3Buckets {
                buckets: b,
                configured,
            } => {
                self.configured = configured;
                let rows = b
                    .iter()
                    .map(|b| {
                        let row = format!("{:<24} {}", b.name, b.created.get(..10).unwrap_or(""));
                        row.trim_end().to_string()
                    })
                    .collect();
                let hay = b.iter().map(|b| b.name.to_ascii_lowercase()).collect();
                self.buckets = b;
                self.base.left.set_rows_with(rows, hay, true);
                self.base.loaded = true;
            }
            Outcome::S3List {
                bucket,
                prefix,
                page,
                append,
            } if self.bucket.as_deref() == Some(bucket.as_str()) && prefix == self.prefix => {
                let (entries, rows, hay) = Self::rows_for(&page, &prefix);
                self.next = page.next;
                if append {
                    self.entries.extend(entries);
                    self.base.mid.extend_with(rows, hay);
                } else {
                    self.entries = entries;
                    self.base.mid.set_rows_with(rows, hay, false);
                    if let Some((child, top)) = self.reselect.take()
                        && let Some(i) = self
                            .entries
                            .iter()
                            .position(|e| *e == Entry::Prefix(child.clone()))
                    {
                        self.base.mid.select_row(i);
                        self.base.mid.top = top.min(self.base.mid.cursor);
                    }
                }
            }
            Outcome::S3Object {
                bucket,
                key,
                meta,
                doc,
                ranged,
            } if self.open_key.as_ref() == Some(&(bucket.clone(), key.clone())) => {
                match self.base.detail.as_mut() {
                    // The next range: same pane, more text.
                    Some(d) if meta.is_empty() && d.ranged.is_some() => {
                        d.replace(doc);
                        d.ranged = ranged;
                    }
                    _ => {
                        let full = self.base.detail.as_ref().is_some_and(|d| d.view.full);
                        let mut d =
                            Detail::with_arc(format!("s3://{bucket}/{key}"), Some(meta), doc);
                        d.view.full = full;
                        d.ranged = ranged;
                        self.base.detail = Some(d);
                    }
                }
            }
            _ => {}
        }
        Act::None
    }

    fn left_title(&self) -> String {
        if self.configured {
            format!("buckets {} (configured)", self.buckets.len())
        } else {
            format!("buckets  {}", self.buckets.len())
        }
    }

    fn mid_title(&self) -> String {
        match &self.bucket {
            None => "objects".into(),
            Some(b) => format!(
                "s3://{b}/{}  {}",
                self.prefix,
                count(self.entries.len(), self.next.is_some())
            ),
        }
    }

    fn mid_hint(&self) -> &'static str {
        if self.bucket.is_none() {
            "Enter on a bucket lists it here"
        } else {
            "(empty)  R re-reads"
        }
    }

    fn summary(&self) -> String {
        match &self.bucket {
            None => format!("S3: {} buckets", self.buckets.len()),
            Some(b) => format!(
                "S3: s3://{b}/{}, {} entries",
                self.prefix,
                self.entries.len()
            ),
        }
    }
}
