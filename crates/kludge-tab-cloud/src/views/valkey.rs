//! Valkey: keys from `SCAN` (the `/` pattern is the server-side `MATCH`)
//! on the left, the selected key's type, TTL and value on the right.

use super::{Act, Base, Focus, View, listed};
use crate::jobs::{Job, Outcome, ViewId};
use crate::window::Detail;

/// The Valkey view.
#[derive(Debug)]
pub struct ValkeyView {
    pub base: Base,
    /// The `SCAN MATCH` pattern.
    pub pattern: String,
    /// Where the next `m` continues (`0` = complete).
    pub cursor: u64,
    /// The key the detail pane is for.
    open_key: Option<String>,
}

impl Default for ValkeyView {
    fn default() -> Self {
        Self {
            base: Base::default(),
            pattern: "*".into(),
            cursor: 0,
            open_key: None,
        }
    }
}

fn ttl_text(ttl: i64) -> String {
    match ttl {
        -1 => "no ttl".into(),
        -2 => "gone".into(),
        t => format!("ttl {t}s"),
    }
}

impl View for ValkeyView {
    fn id(&self) -> ViewId {
        ViewId::Valkey
    }
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }

    fn initial(&mut self) -> Job {
        Job::KvScan {
            cursor: 0,
            pattern: self.pattern.clone(),
            append: false,
        }
    }

    fn open(&mut self) -> Act {
        let Some(i) = self.base.pane.selected() else {
            return Act::None;
        };
        let key = self.base.pane.rows[i].clone();
        self.base.detail = Some(Detail::new(key.clone(), "loading...".into()));
        self.base.focus = Focus::Detail;
        self.open_key = Some(key.clone());
        Act::Run(Job::KvInspect { key })
    }

    fn back(&mut self) -> Act {
        Act::None
    }

    fn refresh(&mut self) -> Act {
        Act::Run(self.initial())
    }

    fn more(&mut self) -> Act {
        if self.cursor == 0 {
            return Act::Note("scan complete".into());
        }
        Act::Run(Job::KvScan {
            cursor: self.cursor,
            pattern: self.pattern.clone(),
            append: true,
        })
    }

    fn copy_row(&self) -> Option<String> {
        self.base
            .pane
            .selected()
            .map(|i| self.base.pane.rows[i].clone())
    }

    fn delete(&self) -> Act {
        Act::Note("the Valkey view has no writes yet".into())
    }

    fn put(&self) -> Act {
        self.delete()
    }

    fn apply_filter(&mut self, f: &str) -> Act {
        let f = f.trim();
        self.pattern = if f.is_empty() {
            "*".into()
        } else if f.contains(['*', '?', '[']) {
            f.to_string()
        } else {
            format!("*{f}*")
        };
        Act::Run(self.initial())
    }

    fn filter_value(&self) -> String {
        if self.pattern == "*" {
            String::new()
        } else {
            self.pattern.clone()
        }
    }

    fn merge(&mut self, o: Outcome) {
        match o {
            Outcome::KvScan {
                pattern,
                page,
                append,
            } if pattern == self.pattern => {
                if append {
                    self.base.pane.extend(page.keys);
                } else {
                    listed(&mut self.base, page.keys);
                }
                self.cursor = page.cursor;
            }
            Outcome::KvDetail(d) if self.open_key.as_deref() == Some(d.key.as_str()) => {
                let title = format!("{} ({}, {})", d.key, d.kind, ttl_text(d.ttl));
                self.base.detail = Some(Detail::new(title, d.body));
            }
            _ => {}
        }
    }

    fn list_title(&self) -> String {
        let more = if self.cursor != 0 { "+ (m more)" } else { "" };
        format!(
            "keys  match {}  {}{more}",
            self.pattern,
            self.base.pane.rows.len()
        )
    }

    fn summary(&self) -> String {
        format!(
            "Valkey: {} keys matching {}{}",
            self.base.pane.rows.len(),
            self.pattern,
            self.open_key
                .as_deref()
                .map(|k| format!(", open: {k}"))
                .unwrap_or_default()
        )
    }
}
