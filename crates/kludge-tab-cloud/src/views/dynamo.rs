//! DynamoDB: tables, then a table's items (a scan, `m` for the next
//! page); the detail is the table's description or an item as JSON.

use kludge_tab_api::Form;
use serde_json::Value;

use super::{Act, Base, Focus, FormKind, View, listed};
use crate::dynamo::{self, TableDesc};
use crate::jobs::{Job, Outcome, ViewId};
use crate::window::Detail;

/// Where the list is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Level {
    #[default]
    Tables,
    Items {
        table: String,
    },
}

/// The DynamoDB view.
#[derive(Debug, Default)]
pub struct DynamoView {
    pub base: Base,
    pub level: Level,
    pub tables: Vec<String>,
    pub desc: Option<TableDesc>,
    /// Items in DynamoDB JSON (parallel to the list rows).
    pub items: Vec<Value>,
    /// `LastEvaluatedKey` for `m`.
    pub next: Option<Value>,
}

impl DynamoView {
    fn selected_item(&self) -> Option<&Value> {
        self.base.pane.selected().and_then(|i| self.items.get(i))
    }

    fn keys(&self) -> Vec<(String, String)> {
        self.desc
            .as_ref()
            .map(|d| d.keys.clone())
            .unwrap_or_default()
    }

    fn show_item(&mut self) {
        if let Some(item) = self.selected_item() {
            let plain = dynamo::plain_item(item);
            let key = dynamo::plain_item(&dynamo::key_of(item, &self.keys()));
            let text = serde_json::to_string_pretty(&plain).unwrap_or_default();
            self.base.detail = Some(Detail::new(format!("item {key}"), text));
        }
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
        match &self.level {
            Level::Tables => Job::DdbTables,
            Level::Items { table } => Job::DdbOpen {
                table: table.clone(),
            },
        }
    }

    fn open(&mut self) -> Act {
        let Some(i) = self.base.pane.selected() else {
            return Act::None;
        };
        match &self.level {
            Level::Tables => {
                let table = self.tables[i].clone();
                self.level = Level::Items {
                    table: table.clone(),
                };
                self.items.clear();
                self.next = None;
                self.desc = None;
                self.base.pane.set_rows(Vec::new(), false);
                self.base.pane.filter.clear();
                self.base.detail = Some(Detail::new(format!("table {table}"), "loading...".into()));
                Act::Run(Job::DdbOpen { table })
            }
            Level::Items { .. } => {
                self.show_item();
                self.base.focus = Focus::Detail;
                Act::None
            }
        }
    }

    fn back(&mut self) -> Act {
        match self.level {
            Level::Tables => Act::None,
            Level::Items { .. } => {
                self.level = Level::Tables;
                self.items.clear();
                self.desc = None;
                self.next = None;
                self.base.detail = None;
                self.base.pane.filter.clear();
                Act::Run(Job::DdbTables)
            }
        }
    }

    fn refresh(&mut self) -> Act {
        Act::Run(self.initial())
    }

    fn more(&mut self) -> Act {
        match (&self.level, &self.next) {
            (Level::Items { table }, Some(start)) => Act::Run(Job::DdbMore {
                table: table.clone(),
                keys: self.keys(),
                start: start.clone(),
            }),
            _ => Act::Note("no more items".into()),
        }
    }

    fn copy_row(&self) -> Option<String> {
        match &self.level {
            Level::Tables => self
                .base
                .pane
                .selected()
                .and_then(|i| self.tables.get(i).cloned()),
            Level::Items { .. } => self
                .selected_item()
                .map(|i| dynamo::plain_item(i).to_string()),
        }
    }

    fn delete(&self) -> Act {
        match (&self.level, self.selected_item()) {
            (Level::Items { table }, Some(item)) if self.desc.is_some() => {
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
        match &self.level {
            Level::Items { table } => {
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
            Level::Tables => Act::Note("P puts an item: open a table first".into()),
        }
    }

    fn merge(&mut self, o: Outcome) {
        match o {
            Outcome::DdbTables(t) if self.level == Level::Tables => {
                self.tables = t.names.clone();
                listed(&mut self.base, t.names);
            }
            Outcome::DdbTable { desc, page, rows }
                if self.level
                    == (Level::Items {
                        table: desc.name.clone(),
                    }) =>
            {
                let text = serde_json::to_string_pretty(&desc.raw).unwrap_or_default();
                let title = format!(
                    "table {} ({}, {} items)",
                    desc.name,
                    desc.status,
                    desc.item_count.map_or("?".into(), |n| n.to_string())
                );
                self.base.detail = Some(Detail::new(title, text));
                self.desc = Some(desc);
                self.items = page.items;
                self.next = page.next;
                listed(&mut self.base, rows);
            }
            Outcome::DdbMore { table, page, rows }
                if self.level
                    == (Level::Items {
                        table: table.clone(),
                    }) =>
            {
                self.items.extend(page.items);
                self.next = page.next;
                self.base.pane.extend(rows);
            }
            _ => {}
        }
    }

    fn list_title(&self) -> String {
        match &self.level {
            Level::Tables => format!("tables  {}", self.tables.len()),
            Level::Items { table } => {
                let more = if self.next.is_some() {
                    "+ (m more)"
                } else {
                    ""
                };
                format!("{table}  {}{more}", self.items.len())
            }
        }
    }

    fn summary(&self) -> String {
        match &self.level {
            Level::Tables => format!("DynamoDB: {} tables", self.tables.len()),
            Level::Items { table } => {
                format!("DynamoDB: {table}, {} items loaded", self.items.len())
            }
        }
    }
}
