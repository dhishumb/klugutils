//! DynamoDB: tables on the left; the open table's items in the middle (a
//! scan, a page of 1000 at a time, `/` matching any attribute's text -
//! or, when the text parses as a condition expression, a server-side
//! filtered scan); `Q` opens the query form (the table or an index, the
//! key condition, a filter, limit, order, consistent read) and its
//! results replace the scan until `Esc`; on the right the table's
//! description, or the selected item as plain JSON (`{"S": ..}`
//! unwrapped; `r` shows it as stored).

use kludge_buffer::json_view::JsonDoc;
use kludge_tab_api::Form;
use serde_json::Value;

use super::{Act, Base, Focus, FormKind, View, count};
use crate::detail::Detail;
use crate::dynamo::{self, ItemSource, QuerySpec, TableDesc};
use crate::export::{ExportForm, ExportSpec, Pending, file_name};
use crate::filter_expr::{self, Cmp, Cond, Func, Lit, Operand, Placeholders, Seg};
use crate::jobs::{Job, Outcome, ViewId};

/// The query form's fields, in order.
pub mod qf {
    pub const INDEX: usize = 0;
    pub const PK: usize = 1;
    pub const SK_OP: usize = 2;
    pub const SK_VAL: usize = 3;
    pub const SK_TO: usize = 4;
    pub const FILTER: usize = 5;
    pub const LIMIT: usize = 6;
    pub const ORDER: usize = 7;
    pub const CONSISTENT: usize = 8;
}

/// The index choice that means the table itself.
pub const TABLE_CHOICE: &str = "table";
/// The sort-key conditions the form offers.
pub const SK_OPS: [&str; 8] = ["none", "=", "<", "<=", ">", ">=", "begins_with", "between"];
/// The query form's default page size.
pub const QUERY_LIMIT: u32 = 100;

/// The DynamoDB view.
#[derive(Debug, Default)]
pub struct DynamoView {
    pub base: Base,
    pub tables: Vec<String>,
    /// The table list came from the profile (`DYNAMODB_TABLES`, else the
    /// legacy `AWS_DYNAMODB_TABLES`), not `ListTables`.
    pub configured: bool,
    /// The table the middle pane lists.
    pub table: Option<String>,
    pub desc: Option<TableDesc>,
    /// Items in DynamoDB JSON (parallel to the middle rows).
    pub items: Vec<Value>,
    /// `LastEvaluatedKey` for the next page.
    pub next: Option<Value>,
    /// Where the items come from: the scan, a filtered scan, a query.
    pub source: ItemSource,
    /// `Count` / `ScannedCount` summed over the pages loaded.
    pub counts: (u64, u64),
    /// The last query form of the open table (`Q` reopens it).
    last_query: Option<Form>,
}

/// `v` as 2-space JSON laid out for the detail.
fn json_doc(v: &Value) -> JsonDoc {
    JsonDoc::build(&v.to_string(), &[])
}

/// A key value typed in the query form as a literal: `"..."` forces a
/// string; else the attribute's declared type (`S` / `N`), else a number
/// when it reads as one.
pub fn key_literal(raw: &str, declared: Option<&str>) -> Result<Lit, String> {
    let t = raw.trim();
    if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
        return Ok(Lit::S(t[1..t.len() - 1].to_string()));
    }
    let number = t.parse::<f64>().is_ok_and(f64::is_finite);
    match declared {
        Some("N") if number => Ok(Lit::N(t.to_string())),
        Some("N") => Err(format!("`{t}` is not a number (the key is N)")),
        Some(_) => Ok(Lit::S(t.to_string())),
        None if number => Ok(Lit::N(t.to_string())),
        None => Ok(Lit::S(t.to_string())),
    }
}

fn hash_and_range(keys: &[(String, String)]) -> (Option<&str>, Option<&str>) {
    let find = |t: &str| keys.iter().find(|(_, k)| k == t).map(|(a, _)| a.as_str());
    (find("HASH"), find("RANGE"))
}

fn index_of(form: &Form) -> Option<String> {
    let i = form.value(qf::INDEX);
    (i != TABLE_CHOICE && !i.is_empty()).then(|| i.to_string())
}

/// The query form over `desc`: `index` (the table, then each index),
/// the partition key's value, the sort-key condition and value(s),
/// `filter`, `limit`, `order`, `consistent`.
pub fn query_form(desc: &TableDesc) -> Form {
    let mut indexes = vec![TABLE_CHOICE];
    indexes.extend(desc.indexes.iter().map(|i| i.name.as_str()));
    let mut form = Form::new(format!("query {}", desc.name), "query")
        .choice("index", &indexes, TABLE_CHOICE)
        .field("partition key =", "")
        .choice("sort key", &SK_OPS, "none")
        .field("value", "")
        .field("and", "")
        .field("filter", "")
        .field("limit", &QUERY_LIMIT.to_string())
        .choice("order", &["asc", "desc"], "asc")
        .toggle("consistent", false)
        .focused(qf::PK);
    sync_query_form(&mut form, desc);
    form
}

/// The query form after a key: the key names follow the index (labels),
/// the sort-key fields are open only as far as the condition needs, a
/// global index has no consistent read.
pub fn sync_query_form(form: &mut Form, desc: &TableDesc) {
    let index = index_of(form);
    let keys = desc.keys_of(index.as_deref()).unwrap_or(&[]);
    let (hash, range) = hash_and_range(keys);
    if let Some(f) = form.fields.get_mut(qf::PK) {
        f.label = format!("{} =", hash.unwrap_or("partition key"));
    }
    if let Some(f) = form.fields.get_mut(qf::SK_OP) {
        f.label = range.unwrap_or("sort key").to_string();
    }
    match range {
        None => {
            form.set_value(qf::SK_OP, "none");
            form.set_disabled(qf::SK_OP, Some("no sort key"));
        }
        Some(_) => form.set_disabled(qf::SK_OP, None),
    }
    let op = form.value(qf::SK_OP).to_string();
    form.set_disabled(qf::SK_VAL, (op == "none").then_some("-"));
    form.set_disabled(qf::SK_TO, (op != "between").then_some("between only"));
    let global = index
        .as_deref()
        .is_some_and(|i| desc.indexes.iter().any(|x| x.name == i && x.global));
    if global {
        form.set_on(qf::CONSISTENT, false);
        form.set_disabled(qf::CONSISTENT, Some("global index: eventual only"));
    } else {
        form.set_disabled(qf::CONSISTENT, None);
    }
}

/// A condition's text as typed (names and values inline), for titles.
fn shown(c: &Cond) -> String {
    let op = |o: &Operand| match o {
        Operand::Path(p) | Operand::Size(p) => {
            let mut s = String::new();
            for seg in p {
                match seg {
                    Seg::Name(n) => {
                        if !s.is_empty() {
                            s.push('.');
                        }
                        s.push_str(n);
                    }
                    Seg::Index(i) => s.push_str(&format!("[{i}]")),
                }
            }
            if matches!(o, Operand::Size(_)) {
                format!("size({s})")
            } else {
                s
            }
        }
        Operand::Lit(Lit::S(s)) => format!("\"{s}\""),
        Operand::Lit(Lit::N(n)) => n.clone(),
        Operand::Lit(Lit::Bool(b)) => b.to_string(),
        Operand::Lit(Lit::Null) => "null".into(),
    };
    match c {
        Cond::Cmp(a, cmp, b) => format!("{} {} {}", op(a), cmp.as_str(), op(b)),
        Cond::Between(a, l, h) => format!("{} between {} and {}", op(a), op(l), op(h)),
        Cond::Func(f, p, arg) => {
            let p = op(&Operand::Path(p.clone()));
            let name = match f {
                Func::BeginsWith => "begins_with",
                _ => "f",
            };
            match arg {
                Some(a) => format!("{name}({p}, {})", op(a)),
                None => format!("{name}({p})"),
            }
        }
        Cond::And(a, b) => format!("{} and {}", shown(a), shown(b)),
        _ => String::new(),
    }
}

/// The query the form describes, or what is wrong (the form's status).
pub fn spec_from_form(form: &Form, desc: &TableDesc) -> Result<QuerySpec, String> {
    let index = index_of(form);
    let keys = desc
        .keys_of(index.as_deref())
        .ok_or_else(|| format!("index {:?}: not in DescribeTable", index))?;
    let (Some(hash), range) = hash_and_range(keys) else {
        return Err(
            "the key schema is unknown (DescribeTable was refused): a query needs it".into(),
        );
    };
    let path = |a: &str| vec![Seg::Name(a.to_string())];
    let pk = form.value(qf::PK);
    if pk.trim().is_empty() {
        return Err(format!("{hash}: type the partition key's value"));
    }
    let lit = |raw: &str, attr: &str| key_literal(raw, desc.attr_type(attr)).map(Operand::Lit);
    let mut cond = Cond::Cmp(
        Operand::Path(path(hash)),
        Cmp::Eq,
        lit(pk, hash).map_err(|e| format!("{hash}: {e}"))?,
    );
    let op = form.value(qf::SK_OP);
    if let (Some(sk), true) = (range, op != "none") {
        let v = form.value(qf::SK_VAL);
        if v.trim().is_empty() {
            return Err(format!("{sk}: type the value to compare with"));
        }
        let v = lit(v, sk).map_err(|e| format!("{sk}: {e}"))?;
        let sk_path = Operand::Path(path(sk));
        let c = match op {
            "=" => Cond::Cmp(sk_path, Cmp::Eq, v),
            "<" => Cond::Cmp(sk_path, Cmp::Lt, v),
            "<=" => Cond::Cmp(sk_path, Cmp::Le, v),
            ">" => Cond::Cmp(sk_path, Cmp::Gt, v),
            ">=" => Cond::Cmp(sk_path, Cmp::Ge, v),
            "begins_with" => Cond::Func(Func::BeginsWith, path(sk), Some(v)),
            "between" => {
                let hi = form.value(qf::SK_TO);
                if hi.trim().is_empty() {
                    return Err(format!("{sk}: between needs the second value (and)"));
                }
                let hi = lit(hi, sk).map_err(|e| format!("{sk}: {e}"))?;
                Cond::Between(sk_path, v, hi)
            }
            other => return Err(format!("sort key: unknown condition {other}")),
        };
        cond = Cond::And(Box::new(cond), Box::new(c));
    }
    let mut ph = Placeholders::new("k", "k");
    let key_condition = filter_expr::render(&cond, &mut ph);
    let (mut names, mut values) = ph.maps();
    let text = form.value(qf::FILTER).trim();
    let filter = if text.is_empty() {
        None
    } else {
        Some(filter_expr::compile(text).map_err(|e| format!("filter: {e}"))?)
    };
    if let Some(f) = &filter {
        names.extend(f.names.clone());
        values.extend(f.values.clone());
    }
    let limit = form.value(qf::LIMIT).trim();
    let limit = if limit.is_empty() {
        QUERY_LIMIT
    } else {
        limit
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| format!("limit: a number of items, not `{limit}`"))?
    };
    let forward = form.value(qf::ORDER) != "desc";
    let consistent = form.is_on(qf::CONSISTENT) && !form.is_disabled(qf::CONSISTENT);
    let mut summary = String::new();
    if let Some(i) = &index {
        summary.push_str(&format!("{i}: "));
    }
    summary.push_str(&shown(&cond));
    if let Some(f) = &filter {
        summary.push_str(&format!(" | filter {}", f.source));
    }
    if !forward {
        summary.push_str(" | desc");
    }
    if consistent {
        summary.push_str(" | consistent");
    }
    Ok(QuerySpec {
        key_condition,
        filter: filter.as_ref().map(|f| f.expression.clone()),
        names,
        values,
        index,
        forward,
        consistent,
        limit,
        key_cond: cond,
        filter_cond: filter.map(|f| f.cond),
        summary,
        projection: None,
    })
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

    fn clear_items(&mut self) {
        self.items.clear();
        self.next = None;
        self.counts = (0, 0);
        self.base.mid.set_rows(Vec::new(), false);
        self.base.mid.filter.clear();
        self.base.mid.prompt = None;
        self.base.load_all = false;
        self.update_footer();
    }

    fn open_table(&mut self, table: String) -> Act {
        if self.table.as_deref() != Some(table.as_str()) {
            self.last_query = None;
        }
        self.table = Some(table.clone());
        self.desc = None;
        self.source = ItemSource::default();
        self.clear_items();
        self.base.detail = Some(Detail::loading(format!("table {table}")));
        Act::Run(Job::DdbOpen { table })
    }

    /// List the open table's items from `source` (from the start).
    fn run_source(&mut self, source: ItemSource) -> Act {
        let Some(table) = self.table.clone() else {
            return Act::None;
        };
        self.source = source.clone();
        self.clear_items();
        Act::Run(Job::DdbItems {
            table,
            keys: self.keys(),
            source,
            start: None,
        })
    }

    /// The query form's submit: run it, or what is wrong.
    pub fn submit_query(&mut self, form: Form) -> Result<Act, Box<(String, Form)>> {
        let Some(desc) = self.desc.clone() else {
            return Err(Box::new(("open a table first".into(), form)));
        };
        match spec_from_form(&form, &desc) {
            Ok(q) => {
                self.last_query = Some(form);
                self.base.focus = Focus::Middle;
                let note = Act::Note(format!("query {}", q.summary));
                Ok(Act::Batch(vec![
                    note,
                    self.run_source(ItemSource::Query(Box::new(q))),
                ]))
            }
            Err(e) => Err(Box::new((e, form))),
        }
    }

    /// The pane footer: what the items are, and the counts.
    fn update_footer(&mut self) {
        // The counts first: the pane is narrow and the condition long.
        let (c, s) = self.counts;
        let more = if self.next.is_some() { "  n more" } else { "" };
        let what = match &self.source {
            ItemSource::Scan(None) => "scan".to_string(),
            ItemSource::Scan(Some(f)) => format!("filter {}", f.source),
            ItemSource::Query(q) => format!("query {}", q.summary),
        };
        self.base.mid.footer = self
            .table
            .as_ref()
            .map(|_| format!("{c}/{s} scanned{more}  {what}"));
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
                let cursor = self.base.mid.cursor;
                let a = if self.source == ItemSource::default() {
                    let t = t.clone();
                    self.open_table(t)
                } else {
                    self.run_source(self.source.clone())
                };
                self.base.mid.cursor = cursor;
                a
            }
        }
    }

    fn next_page(&self) -> Option<Job> {
        Some(Job::DdbItems {
            table: self.table.clone()?,
            keys: self.keys(),
            source: self.source.clone(),
            start: Some(self.next.clone()?),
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

    fn query(&mut self, _f: Focus) -> Act {
        let (Some(table), Some(desc)) = (&self.table, &self.desc) else {
            return Act::Note("Q queries a table: open one first (Enter on the left)".into());
        };
        if desc.keys.is_empty() {
            return Act::Note(format!(
                "Q needs {table}'s key schema, and DescribeTable was refused"
            ));
        }
        let form = match &self.last_query {
            Some(f) => f.clone(),
            None => query_form(desc),
        };
        Act::Form {
            kind: FormKind::DdbQuery {
                table: table.clone(),
                desc: Box::new(desc.clone()),
            },
            form,
        }
    }

    fn filter_done(&mut self, f: Focus) -> Act {
        if f != Focus::Middle || self.table.is_none() {
            return Act::None;
        }
        let text = self.base.mid.filter.trim().to_string();
        if text.is_empty() {
            return Act::None;
        }
        match filter_expr::compile(&text) {
            Ok(c) => {
                let expr = c.expression.clone();
                let a = self.run_source(ItemSource::Scan(Some(Box::new(c))));
                match a {
                    Act::Run(job) => Act::Batch(vec![
                        Act::Note(format!("filter expression (scan): {expr}")),
                        Act::Run(job),
                    ]),
                    other => other,
                }
            }
            Err(e) => Act::Note(format!(
                "plain-text filter of the loaded items (not an expression: {e})"
            )),
        }
    }

    fn clear(&mut self, f: Focus) -> Act {
        if let Some(p) = self.base.pane_mut(f)
            && !p.filter.is_empty()
        {
            p.set_filter("");
            return Act::Note("filter cleared".into());
        }
        if f == Focus::Middle && self.table.is_some() && self.source != ItemSource::default() {
            let was = match &self.source {
                ItemSource::Query(_) => "query",
                ItemSource::Scan(_) => "filter",
            };
            let a = self.run_source(ItemSource::default());
            return Act::Batch(vec![Act::Note(format!("{was} cleared: the scan")), a]);
        }
        Act::None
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
            (Focus::Middle, Some(table)) => {
                let what = match &self.source {
                    ItemSource::Scan(None) => String::new(),
                    ItemSource::Scan(Some(_)) => " (filter)".into(),
                    ItemSource::Query(_) => " (query)".into(),
                };
                Act::Export(ExportForm::new(
                    format!("export items of {table}{what}"),
                    &format!("{}.jsonl", file_name(table)),
                    Pending::DdbItems {
                        table: table.clone(),
                        keys: self.keys(),
                        selected: self.selected_item().cloned(),
                        filter: self.base.mid.filter.clone(),
                        source: self.source.clone(),
                    },
                ))
            }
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
            } if self.table.as_deref() == Some(desc.name.as_str())
                && self.source == ItemSource::default() =>
            {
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
                self.counts = (page.count, page.scanned);
                self.items = page.items;
                self.next = page.next;
                let cursor = self.base.mid.cursor;
                self.base.mid.set_rows_with(rows, hay, false);
                self.base.mid.move_by(cursor as isize);
                self.update_footer();
            }
            Outcome::DdbItems {
                table,
                source,
                page,
                rows,
                hay,
                append,
            } if self.table.as_deref() == Some(table.as_str()) && source == self.source => {
                if append {
                    self.counts.0 += page.count;
                    self.counts.1 += page.scanned;
                    self.items.extend(page.items);
                    self.base.mid.extend_with(rows, hay);
                } else {
                    self.counts = (page.count, page.scanned);
                    self.items = page.items;
                    let cursor = self.base.mid.cursor;
                    self.base.mid.set_rows_with(rows, hay, false);
                    self.base.mid.move_by(cursor as isize);
                }
                self.next = page.next;
                self.update_footer();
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
            Some(t) => {
                let what = match &self.source {
                    ItemSource::Scan(None) => "",
                    ItemSource::Scan(Some(_)) => " (filter)",
                    ItemSource::Query(_) => " (query)",
                };
                format!(
                    "{t}{what}  {}",
                    count(self.items.len(), self.next.is_some())
                )
            }
        }
    }

    fn mid_hint(&self) -> &'static str {
        match (&self.table, &self.source) {
            (None, _) => "Enter on a table scans it here",
            (_, ItemSource::Scan(None)) => "(no items)  R re-reads",
            (_, _) => "(no items match)  Esc back to the scan",
        }
    }

    fn summary(&self) -> String {
        match &self.table {
            None => format!("DynamoDB: {} tables", self.tables.len()),
            Some(t) => format!("DynamoDB: {t}, {} items loaded", self.items.len()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kludge_tab_api::FieldKind;
    use serde_json::json;

    fn orders() -> TableDesc {
        dynamo::describe_table(&crate::mock::orders_fixture().0)
    }

    fn form_with(desc: &TableDesc, set: &[(usize, &str)]) -> Form {
        let mut f = query_form(desc);
        for (i, v) in set {
            f.set_value(*i, v);
            sync_query_form(&mut f, desc);
        }
        f
    }

    /// Plan test 2 (the form half): the index choice lists the indexes
    /// of a `DescribeTable` fixture; the labels follow the index; a GSI
    /// has no consistent read and a hash-only index no sort condition.
    #[test]
    fn the_index_choice_lists_the_indexes() {
        let d = orders();
        assert_eq!(d.indexes.len(), 3);
        assert_eq!(d.attr_type("created"), Some("N"));
        let f = query_form(&d);
        assert_eq!(
            f.fields[qf::INDEX].kind,
            FieldKind::Choice(
                ["table", "by-status", "by-total", "by-customer-total"]
                    .map(String::from)
                    .to_vec()
            )
        );
        assert_eq!(f.fields[qf::PK].label, "customer =");
        assert_eq!(f.fields[qf::SK_OP].label, "created");
        assert!(f.is_disabled(qf::SK_VAL) && f.is_disabled(qf::SK_TO));
        assert!(!f.is_disabled(qf::CONSISTENT));
        let f = form_with(&d, &[(qf::INDEX, "by-status")]);
        assert_eq!(f.fields[qf::PK].label, "status =");
        assert!(f.is_disabled(qf::CONSISTENT), "a GSI reads eventually");
        let f = form_with(&d, &[(qf::INDEX, "by-total")]);
        assert_eq!(f.fields[qf::PK].label, "total =");
        assert!(f.is_disabled(qf::SK_OP), "no sort key");
        let f = form_with(&d, &[(qf::INDEX, "by-customer-total")]);
        assert_eq!(f.fields[qf::SK_OP].label, "total");
        assert!(
            !f.is_disabled(qf::CONSISTENT),
            "an LSI may read consistently"
        );
        let f = form_with(&d, &[(qf::SK_OP, "between")]);
        assert!(!f.is_disabled(qf::SK_VAL) && !f.is_disabled(qf::SK_TO));
    }

    /// Plan test 2: each sort-key condition builds its
    /// `KeyConditionExpression`; key values are typed by the attribute.
    #[test]
    fn each_sort_condition_builds_the_key_condition() {
        let d = orders();
        for (op, want) in [
            ("none", "#k0 = :k0"),
            ("=", "#k0 = :k0 AND #k1 = :k1"),
            ("<", "#k0 = :k0 AND #k1 < :k1"),
            ("<=", "#k0 = :k0 AND #k1 <= :k1"),
            (">", "#k0 = :k0 AND #k1 > :k1"),
            (">=", "#k0 = :k0 AND #k1 >= :k1"),
            ("begins_with", "#k0 = :k0 AND begins_with(#k1, :k1)"),
            ("between", "#k0 = :k0 AND #k1 BETWEEN :k1 AND :k2"),
        ] {
            let f = form_with(
                &d,
                &[
                    (qf::PK, "c1"),
                    (qf::SK_OP, op),
                    (qf::SK_VAL, "1100"),
                    (qf::SK_TO, "1200"),
                ],
            );
            let q = spec_from_form(&f, &d).unwrap_or_else(|e| panic!("{op}: {e}"));
            assert_eq!(q.key_condition, want, "{op}");
            assert_eq!(q.names["#k0"], json!("customer"));
            assert_eq!(q.values[":k0"], json!({"S": "c1"}));
            if op != "none" {
                assert_eq!(q.names["#k1"], json!("created"));
                assert_eq!(
                    q.values[":k1"],
                    json!({"N": "1100"}),
                    "{op}: N by the definition"
                );
            }
            assert_eq!(
                (q.index.as_deref(), q.forward, q.limit),
                (None, true, QUERY_LIMIT)
            );
        }
        // An index, a filter merged in, desc, a limit, consistent.
        let mut f = form_with(
            &d,
            &[
                (qf::INDEX, "by-customer-total"),
                (qf::PK, "\"c2\""),
                (qf::SK_OP, ">"),
                (qf::SK_VAL, "10"),
                (
                    qf::FILTER,
                    "status = \"open\" AND attribute_exists(created)",
                ),
                (qf::LIMIT, "25"),
                (qf::ORDER, "desc"),
            ],
        );
        f.set_on(qf::CONSISTENT, true);
        let q = spec_from_form(&f, &d).unwrap();
        assert_eq!(q.index.as_deref(), Some("by-customer-total"));
        assert_eq!(
            q.filter.as_deref(),
            Some("#n0 = :v0 AND attribute_exists(#n1)")
        );
        assert_eq!(
            Value::Object(q.names.clone()),
            json!({"#k0": "customer", "#k1": "total", "#n0": "status", "#n1": "created"})
        );
        assert_eq!(q.values[":v0"], json!({"S": "open"}));
        assert!(!q.forward && q.consistent && q.limit == 25);
        assert_eq!(
            q.summary,
            "by-customer-total: customer = \"c2\" and total > 10 | filter status = \"open\" AND attribute_exists(created) | desc | consistent"
        );
        let body = dynamo::query_body("orders", &q, q.limit, Some(&json!({"k": 1})));
        assert_eq!(body["IndexName"], "by-customer-total");
        assert_eq!(body["ScanIndexForward"], false);
        assert_eq!(body["ConsistentRead"], true);
        assert_eq!(body["Limit"], 25);
        assert_eq!(body["ExclusiveStartKey"], json!({"k": 1}));
        assert_eq!(
            body["FilterExpression"],
            "#n0 = :v0 AND attribute_exists(#n1)"
        );
    }

    #[test]
    fn query_form_errors_say_what() {
        let d = orders();
        let e = |set: &[(usize, &str)]| spec_from_form(&form_with(&d, set), &d).unwrap_err();
        assert_eq!(e(&[]), "customer: type the partition key's value");
        assert_eq!(
            e(&[(qf::PK, "c1"), (qf::SK_OP, ">")]),
            "created: type the value to compare with"
        );
        assert_eq!(
            e(&[(qf::PK, "c1"), (qf::SK_OP, ">"), (qf::SK_VAL, "soon")]),
            "created: `soon` is not a number (the key is N)"
        );
        let bad = e(&[(qf::PK, "c1"), (qf::FILTER, "status =")]);
        assert!(bad.starts_with("filter: col 9:"), "{bad}");
        assert_eq!(
            e(&[(qf::PK, "c1"), (qf::LIMIT, "lots")]),
            "limit: a number of items, not `lots`"
        );
        // `"..."` forces a string; an undeclared attribute is detected.
        assert_eq!(key_literal("\"42\"", Some("N")), Ok(Lit::S("42".into())));
        assert_eq!(key_literal("42", None), Ok(Lit::N("42".into())));
        assert_eq!(key_literal("42", Some("S")), Ok(Lit::S("42".into())));
        assert_eq!(key_literal("ada", None), Ok(Lit::S("ada".into())));
        // No key schema (a refused DescribeTable): no query.
        let blind = TableDesc {
            name: "t".into(),
            ..TableDesc::default()
        };
        assert!(
            spec_from_form(&query_form(&blind), &blind)
                .unwrap_err()
                .contains("DescribeTable was refused")
        );
    }
}
