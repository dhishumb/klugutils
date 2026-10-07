//! DynamoDB: tables on the left; the open table's items in the middle (a
//! scan, a page of 1000 at a time, `/` matching any attribute's text);
//! on the right the table's description, or the selected item as plain
//! JSON (`{"S": ..}` unwrapped; `r` shows it as stored).

use kludge_buffer::json_view::JsonDoc;
use kludge_tab_api::Form;
use serde_json::Value;

use super::{Act, Base, Focus, FormKind, View, count};
use crate::detail::Detail;
use crate::dynamo::{self, TableDesc};
use crate::export::{ExportForm, ExportSpec, Pending, file_name};
use crate::jobs::{Job, Outcome, ViewId};

/// The DynamoDB view.
#[derive(Debug, Default)]
pub struct DynamoView {
    pub base: Base,
    pub tables: Vec<String>,
    /// The table list came from the profile (`DYNAMODB_TABLES` or the
    /// legacy `AWS_DYNAMODB_TABLES`), not `ListTables`.
    pub configured: bool,
    /// The table the middle pane lists.
    pub table: Option<String>,
    pub desc: Option<TableDesc>,
    /// Items in DynamoDB JSON (parallel to the middle rows).
    pub items: Vec<Value>,
    /// `LastEvaluatedKey` for the next page.
    pub next: Option<Value>,
}

/// `v` as 2-space JSON laid out for the detail.
fn json_doc(v: &Value) -> JsonDoc {
    JsonDoc::build(&v.to_string(), &[])
}

impl DynamoView {
    fn selected_item(&self) -> Option<&Value> {
        self.base.mid.selected().and_then(|i| self.items.get(i))
    }

    fn keys(&self) -> Vec<(String, String)> {
        self.desc
            .as_ref()
            .map(|d| d.keys.clone())
            .unwrap_or_default()
    }

    fn show_item(&mut self) -> bool {
        let Some(item) = self.selected_item() else {
            return false;
        };
        let key = dynamo::plain_item(&dynamo::key_of(item, &self.keys()));
        let title = format!("item {key}");
        let full = self.base.detail.as_ref().is_some_and(|d| d.view.full);
        let raw = self.base.detail.as_ref().is_some_and(|d| d.show_raw);
        let mut d = Detail::with_doc(
            title,
            self.table.as_ref().map(|t| format!("{t}  r: raw / plain")),
            json_doc(&dynamo::plain_item(item)),
        )
        .with_raw(json_doc(item));
        d.view.full = full;
        d.show_raw = raw;
        if raw {
            d.view = kludge_buffer::json_view::DocView::for_doc(&d.doc(), full);
        }
        self.base.detail = Some(d);
        true
    }

    fn open_table(&mut self, table: String) -> Act {
        self.table = Some(table.clone());
        self.items.clear();
        self.next = None;
        self.desc = None;
        self.base.mid.set_rows(Vec::new(), false);
        self.base.mid.filter.clear();
        self.base.mid.prompt = None;
        self.base.load_all = false;
        self.base.detail = Some(Detail::loading(format!("table {table}")));
        Act::Run(Job::DdbOpen { table })
    }
}

impl View for DynamoView {
    fn id(&self) -> ViewId {
        ViewId::Dynamo
    }
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }

    fn initial(&mut self) -> Job {
        Job::DdbTables
    }

    fn open_left(&mut self) -> Act {
        let Some(table) = self
            .base
            .left
            .selected()
            .and_then(|i| self.tables.get(i).cloned())
        else {
            return Act::None;
        };
        self.base.focus = Focus::Middle;
        self.open_table(table)
    }

    fn open_mid(&mut self) -> Act {
        if self.show_item() {
            self.base.focus = Focus::Detail;
        }
        Act::None
    }

    fn up_mid(&mut self) -> Option<Act> {
        None
    }

    fn refresh(&mut self, f: Focus) -> Act {
        match (f, &self.table) {
            (Focus::Left, _) | (_, None) => Act::Run(Job::DdbTables),
            (_, Some(t)) => {
                let t = t.clone();
                let cursor = self.base.mid.cursor;
                let a = self.open_table(t);
                self.base.mid.cursor = cursor;
                a
            }
        }
    }

    fn next_page(&self) -> Option<Job> {
        Some(Job::DdbMore {
            table: self.table.clone()?,
            keys: self.keys(),
            start: self.next.clone()?,
        })
    }

    fn copy_row(&self, f: Focus) -> Option<String> {
        match f {
            Focus::Left => self
                .base
                .left
                .selected()
                .and_then(|i| self.tables.get(i).cloned()),
            _ => self
                .selected_item()
                .map(|i| dynamo::plain_item(i).to_string()),
        }
    }

    fn delete(&self) -> Act {
        match (&self.table, self.selected_item()) {
            (Some(table), Some(item)) if self.desc.is_some() => {
                let key = dynamo::key_of(item, &self.keys());
                Act::Confirm {
                    msg: format!("delete item {} from {table}?", dynamo::plain_item(&key)),
                    job: Job::DdbDelete {
                        table: table.clone(),
                        key,
                    },
                }
            }
            _ => Act::Note("D deletes an item: open a table and pick one".into()),
        }
    }

    fn put(&self) -> Act {
        match &self.table {
            Some(table) => {
                let prefill = self
                    .selected_item()
                    .map(Value::to_string)
                    .unwrap_or_else(|| "{}".into());
                Act::Form {
                    kind: FormKind::DdbPut {
                        table: table.clone(),
                    },
                    form: Form::new(format!("put an item into {table} (DynamoDB JSON)"), "put")
                        .field("item", &prefill),
                }
            }
            None => Act::Note("P puts an item: open a table first".into()),
        }
    }

    fn export(&self, f: Focus) -> Act {
        match (f, &self.table) {
            (Focus::Detail, _) => match &self.base.detail {
                Some(d) if !d.loading => Act::Export(ExportForm::new(
                    format!("export {}", d.title),
                    "item.json",
                    Pending::Fixed(ExportSpec::Text {
                        text: std::sync::Arc::new(d.shown_text()),
                    }),
                )),
                _ => Act::None,
            },
            (Focus::Middle, Some(table)) => Act::Export(ExportForm::new(
                format!("export items of {table}"),
                &format!("{}.jsonl", file_name(table)),
                Pending::DdbItems {
                    table: table.clone(),
                    keys: self.keys(),
                    selected: self.selected_item().cloned(),
                    filter: self.base.mid.filter.clone(),
                },
            )),
            _ => Act::Note("s exports items (middle) or an item (detail)".into()),
        }
    }

    fn merge(&mut self, o: Outcome) -> Act {
        match o {
            Outcome::DdbTables {
                page: t,
                configured,
            } => {
                self.configured = configured;
                self.tables = t.names.clone();
                self.base.left.set_rows(t.names, true);
                self.base.loaded = true;
            }
            Outcome::DdbTable {
                desc,
                page,
                rows,
                hay,
            } if self.table.as_deref() == Some(desc.name.as_str()) => {
                let title = format!(
                    "table {} ({}, {} items)",
                    desc.name,
                    desc.status,
                    desc.item_count.map_or("?".into(), |n| n.to_string())
                );
                if self.base.detail.as_ref().is_none_or(|d| d.loading) {
                    self.base.detail = Some(Detail::with_doc(title, None, json_doc(&desc.raw)));
                }
                self.desc = Some(desc);
                self.items = page.items;
                self.next = page.next;
                let cursor = self.base.mid.cursor;
                self.base.mid.set_rows_with(rows, hay, false);
                self.base.mid.move_by(cursor as isize);
            }
            Outcome::DdbMore {
                table,
                page,
                rows,
                hay,
            } if self.table.as_deref() == Some(table.as_str()) => {
                self.items.extend(page.items);
                self.next = page.next;
                self.base.mid.extend_with(rows, hay);
            }
            _ => {}
        }
        Act::None
    }

    fn left_title(&self) -> String {
        if self.configured {
            format!("tables {} (configured)", self.tables.len())
        } else {
            format!("tables  {}", self.tables.len())
        }
    }

    fn mid_title(&self) -> String {
        match &self.table {
            None => "items".into(),
            Some(t) => format!("{t}  {}", count(self.items.len(), self.next.is_some())),
        }
    }

    fn mid_hint(&self) -> &'static str {
        if self.table.is_none() {
            "Enter on a table scans it here"
        } else {
            "(no items)  R re-reads"
        }
    }

    fn summary(&self) -> String {
        match &self.table {
            None => format!("DynamoDB: {} tables", self.tables.len()),
            Some(t) => format!("DynamoDB: {t}, {} items loaded", self.items.len()),
        }
    }
}
