//! `s`: export what a pane shows to a local file, on a worker.
//!
//! | Where | What | Formats |
//! | --- | --- | --- |
//! | S3 detail | the object's whole body (8 MB ranges) | as stored |
//! | S3 middle | the prefix listing, every page | CSV `kind,key,size,modified,etag` |
//! | DynamoDB detail | the item as shown (plain or raw) | JSON |
//! | DynamoDB middle | the selected item, or every item of the scan | JSON lines / CSV |
//! | Valkey detail | the key's value (a string as stored) | as stored / JSON |
//! | Valkey middle | the listed keys `{key, type, ttl, value}` | JSON / JSON lines |
//!
//! The path is relative to the session's cwd (`~/` is home). A file that
//! exists is never overwritten without a confirm: the worker opens with
//! `create_new` and answers [`crate::jobs::Outcome::ExportExists`]; the
//! tab asks, and re-runs with `overwrite`. Progress comes back as
//! partial outcomes; `Esc` cancels (the partial file is removed).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};
use serde_json::{Map, Value, json};
use tokio::io::AsyncWriteExt;

use crate::Backends;
use crate::aws::{Access, CloudResult};
use crate::dynamo::{self, ItemSource};
use crate::jobs::{self, Outcome};
use crate::valkey;
use crate::window::sanitize;

/// An output format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Json,
    Jsonl,
    Csv,
}

/// What to export.
#[derive(Clone, Debug)]
pub enum ExportSpec {
    /// An object's whole body.
    S3Object { bucket: String, key: String },
    /// Every entry under a prefix (the pane's filter applied), as CSV.
    S3Listing {
        bucket: String,
        prefix: String,
        filter: String,
    },
    /// Items: `items` given (the selection) or every item `source` gives
    /// (the pane's scan, filtered scan or query, paginated; the text
    /// filter applied to each item's text).
    DdbItems {
        table: String,
        keys: Vec<(String, String)>,
        items: Option<Vec<Value>>,
        format: Format,
        filter: String,
        source: ItemSource,
    },
    /// Keys as `{key, type, ttl, value}`.
    KvKeys { keys: Vec<String>, format: Format },
    /// One key's value: a string as stored, a collection as JSON.
    KvValue { key: String },
    /// Text already on screen.
    Text { text: Arc<String> },
}

/// Rows the progress line counts in.
const PROGRESS_EVERY: usize = 200;

/// S3 object exports read this much per range.
const OBJECT_CHUNK: u64 = 8 * 1024 * 1024;

/// Resolve `raw` against `cwd` (`~/` = home).
pub fn resolve(raw: &str, cwd: &Path) -> PathBuf {
    let p = match raw.strip_prefix("~/") {
        Some(rest) => std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join(rest))
            .unwrap_or_else(|| PathBuf::from(raw)),
        None => PathBuf::from(raw),
    };
    if p.is_absolute() { p } else { cwd.join(p) }
}

/// One CSV field, quoted when it must be.
pub fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn cell(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

/// Plain items as CSV: the key attributes first, then every other
/// attribute name seen, sorted.
pub fn items_csv(items: &[Value], keys: &[(String, String)]) -> String {
    let mut cols: Vec<String> = keys.iter().map(|(k, _)| k.clone()).collect();
    let mut rest = std::collections::BTreeSet::new();
    for i in items {
        if let Some(o) = i.as_object() {
            for k in o.keys() {
                if !cols.contains(k) {
                    rest.insert(k.clone());
                }
            }
        }
    }
    cols.extend(rest);
    let mut out = cols
        .iter()
        .map(|c| csv_field(c))
        .collect::<Vec<_>>()
        .join(",");
    out.push('\n');
    for i in items {
        let row: Vec<String> = cols.iter().map(|c| csv_field(&cell(i.get(c)))).collect();
        out.push_str(&row.join(","));
        out.push('\n');
    }
    out
}

/// A key's value as JSON for `{key, type, ttl, value}`.
pub fn kv_value(d: &valkey::KeyDetail) -> Value {
    match d.kind.as_str() {
        "string" => Value::String(d.body.clone()),
        _ => serde_json::from_str(&d.body).unwrap_or_else(|_| Value::String(d.body.clone())),
    }
}

/// DynamoDB items through the filter: JSON lines straight out, or kept
/// in `all` for CSV (its columns need every item first).
async fn emit_items(
    out: &mut Out,
    items: &[Value],
    f: &str,
    csv: bool,
    all: &mut Vec<Value>,
) -> CloudResult<usize> {
    let mut n = 0;
    for raw in items {
        let plain = dynamo::plain_item(raw);
        if !f.is_empty() && !plain.to_string().to_ascii_lowercase().contains(f) {
            continue;
        }
        n += 1;
        if csv {
            all.push(plain);
        } else {
            let mut line = plain.to_string();
            line.push('\n');
            out.put(line.as_bytes()).await?;
        }
    }
    Ok(n)
}

/// How many of what went out (`3`, `"items"`).
type Sent = (usize, &'static str);

struct Out {
    file: tokio::io::BufWriter<tokio::fs::File>,
    bytes: u64,
}

impl Out {
    async fn put(&mut self, s: &[u8]) -> CloudResult<()> {
        self.bytes += s.len() as u64;
        self.file
            .write_all(s)
            .await
            .map_err(|e| format!("export write: {e}"))
    }
}

/// Run `spec` into `path`. `Ok(None)` = the file exists and `overwrite`
/// was off (nothing written); `progress` gets a line now and then.
pub async fn run(
    spec: &ExportSpec,
    b: &Backends,
    a: &Access,
    path: &Path,
    overwrite: bool,
    cancel: &AtomicBool,
    progress: &(dyn Fn(Outcome) + Send + Sync),
) -> CloudResult<Option<String>> {
    let mut opts = tokio::fs::OpenOptions::new();
    opts.write(true);
    if overwrite {
        opts.create(true).truncate(true);
    } else {
        opts.create_new(true);
    }
    let file = match opts.open(path).await {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(None),
        Err(e) => return Err(format!("export {}: {e}", path.display())),
    };
    let mut out = Out {
        file: tokio::io::BufWriter::new(file),
        bytes: 0,
    };
    let r = write(spec, b, a, &mut out, cancel, progress).await;
    let flushed = out.file.flush().await.map_err(|e| format!("export: {e}"));
    let cancelled = cancel.load(Ordering::Relaxed);
    let r = r.and_then(|sent| flushed.map(|()| sent));
    match r {
        Ok((n, what)) if !cancelled => Ok(Some(format!(
            "exported {n} {what} to {} ({})",
            path.display(),
            jobs::size(out.bytes)
        ))),
        r => {
            drop(out);
            let _ = tokio::fs::remove_file(path).await;
            r.map(|_| Some(format!("export cancelled ({} removed)", path.display())))
        }
    }
}

async fn write(
    spec: &ExportSpec,
    b: &Backends,
    a: &Access,
    out: &mut Out,
    cancel: &AtomicBool,
    progress: &(dyn Fn(Outcome) + Send + Sync),
) -> CloudResult<Sent> {
    let stop = || cancel.load(Ordering::Relaxed);
    match spec {
        ExportSpec::Text { text } => {
            out.put(text.as_bytes()).await?;
            Ok((1, "value"))
        }
        ExportSpec::S3Object { bucket, key } => {
            let meta = b.s3.head(a, bucket, key).await?;
            let mut at = 0;
            while at < meta.size && !stop() {
                let len = OBJECT_CHUNK.min(meta.size - at);
                let chunk = b.s3.get_range(a, bucket, key, at, len).await?;
                if chunk.is_empty() {
                    break;
                }
                at += chunk.len() as u64;
                out.put(&chunk).await?;
                progress(Outcome::Progress(format!(
                    "export: {} of {}",
                    jobs::size(at),
                    jobs::size(meta.size)
                )));
            }
            Ok((1, "object"))
        }
        ExportSpec::S3Listing {
            bucket,
            prefix,
            filter,
        } => {
            let f = filter.to_ascii_lowercase();
            out.put(b"kind,key,size,modified,etag\n").await?;
            let mut token: Option<String> = None;
            let mut n = 0;
            loop {
                if stop() {
                    break;
                }
                let page =
                    b.s3.list(a, bucket, prefix, Some("/"), token.as_deref())
                        .await?;
                let pass = |k: &str| {
                    f.is_empty()
                        || k.strip_prefix(prefix.as_str())
                            .unwrap_or(k)
                            .to_ascii_lowercase()
                            .contains(&f)
                };
                for p in page.prefixes.iter().filter(|p| pass(p)) {
                    out.put(format!("prefix,{},,,\n", csv_field(p)).as_bytes())
                        .await?;
                    n += 1;
                }
                for o in page
                    .objects
                    .iter()
                    .filter(|o| o.key != *prefix && pass(&o.key))
                {
                    let line = format!(
                        "object,{},{},{},{}\n",
                        csv_field(&o.key),
                        o.size,
                        csv_field(&o.modified),
                        csv_field(&o.etag)
                    );
                    out.put(line.as_bytes()).await?;
                    n += 1;
                }
                progress(Outcome::Progress(format!("export: {n} entries")));
                token = page.next;
                if token.is_none() {
                    break;
                }
            }
            Ok((n, "entries"))
        }
        ExportSpec::DdbItems {
            table,
            keys,
            items,
            format,
            filter,
            source,
        } => {
            let f = filter.to_ascii_lowercase();
            let csv = *format == Format::Csv;
            let mut all: Vec<Value> = Vec::new();
            let mut n = 0;
            match items {
                Some(list) => n += emit_items(out, list, &f, csv, &mut all).await?,
                None => {
                    let mut start: Option<Value> = None;
                    loop {
                        if stop() {
                            break;
                        }
                        let page = match source {
                            ItemSource::Scan(filter) => {
                                b.ddb
                                    .scan(
                                        a,
                                        table,
                                        filter.as_deref(),
                                        jobs::ITEMS_PAGE,
                                        start.as_ref(),
                                    )
                                    .await?
                            }
                            // The pane's query, in pages of at least
                            // `ITEMS_PAGE`.
                            ItemSource::Query(q) => {
                                let limit = q.limit.max(jobs::ITEMS_PAGE);
                                b.ddb.query(a, table, q, limit, start.as_ref()).await?
                            }
                        };
                        n += emit_items(out, &page.items, &f, csv, &mut all).await?;
                        progress(Outcome::Progress(format!("export: {n} items")));
                        start = page.next;
                        if start.is_none() {
                            break;
                        }
                    }
                }
            }
            if *format == Format::Csv {
                out.put(items_csv(&all, keys).as_bytes()).await?;
            }
            Ok((n, "items"))
        }
        ExportSpec::KvKeys { keys, format } => {
            if *format == Format::Json {
                out.put(b"[\n").await?;
            }
            let mut n = 0;
            for k in keys {
                if stop() {
                    break;
                }
                let d = valkey::inspect(&*b.kv, a, k).await?;
                let row = json!({
                    "key": d.key,
                    "type": d.kind,
                    "ttl": d.ttl,
                    "value": kv_value(&d),
                });
                let mut line = String::new();
                if *format == Format::Json && n > 0 {
                    line.push_str(",\n");
                }
                if *format == Format::Json {
                    line.push_str("  ");
                }
                line.push_str(&row.to_string());
                if *format == Format::Jsonl {
                    line.push('\n');
                }
                out.put(line.as_bytes()).await?;
                n += 1;
                if n % PROGRESS_EVERY == 0 {
                    progress(Outcome::Progress(format!(
                        "export: {n} of {} keys",
                        keys.len()
                    )));
                }
            }
            if *format == Format::Json {
                out.put(b"\n]\n").await?;
            }
            Ok((n, "keys"))
        }
        ExportSpec::KvValue { key } => {
            let d = valkey::inspect(&*b.kv, a, key).await?;
            if d.kind == "string" {
                // As stored, not the display text.
                let raw = b.kv.get(a, key).await?.unwrap_or_default();
                out.put(&raw).await?;
            } else {
                let mut v = serde_json::to_string_pretty(&kv_value(&d)).unwrap_or_default();
                v.push('\n');
                out.put(v.as_bytes()).await?;
            }
            Ok((1, "value"))
        }
    }
}

/// A plain object from `{attr: av}` pairs kept in order (tests).
#[doc(hidden)]
pub fn obj(pairs: &[(&str, Value)]) -> Value {
    let mut m = Map::new();
    for (k, v) in pairs {
        m.insert((*k).to_string(), v.clone());
    }
    Value::Object(m)
}

// ---------------------------------------------------------------- form

/// What the chooser's choices mean, per kind of export.
#[derive(Clone, Debug)]
pub enum Pending {
    /// No choices: export `spec` as is.
    Fixed(ExportSpec),
    /// DynamoDB middle: choices `items` (selected / all) and `format`
    /// (jsonl / csv).
    DdbItems {
        table: String,
        keys: Vec<(String, String)>,
        selected: Option<Value>,
        filter: String,
        source: ItemSource,
    },
    /// Valkey middle: choice `format` (json / jsonl).
    KvKeys { keys: Vec<String> },
    /// Adapt: choice `what` - the combined provider JSON, or the section
    /// on screen.
    Adapt {
        provider: Arc<String>,
        section: Arc<String>,
    },
}

/// The export chooser: a path field and zero or more choice rows.
///
/// ```text
/// +- export users ----------------------------------+
/// | path    users.jsonl_                            |
/// | items   < all >  selected                       |
/// | format  < jsonl >  csv                          |
/// |  Enter export  Tab next  Left/Right choose  Esc |
/// +-------------------------------------------------+
/// ```
#[derive(Clone, Debug)]
pub struct ExportForm {
    pub title: String,
    pub path: String,
    /// `(label, options, chosen)`.
    pub choices: Vec<(&'static str, Vec<&'static str>, usize)>,
    /// 0 = the path, `i` = choice `i - 1`.
    pub field: usize,
    pub pending: Pending,
}

/// What a key did to the chooser.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormKey {
    Continue,
    Submit,
    Cancel,
}

impl ExportForm {
    /// A chooser titled `title`, path prefilled.
    pub fn new(title: impl Into<String>, path: &str, pending: Pending) -> Self {
        let choices = match &pending {
            Pending::Fixed(_) => Vec::new(),
            Pending::DdbItems { selected, .. } => {
                let mut items = vec!["all"];
                if selected.is_some() {
                    items.push("selected");
                }
                vec![("items", items, 0), ("format", vec!["jsonl", "csv"], 0)]
            }
            Pending::KvKeys { .. } => vec![("format", vec!["json", "jsonl"], 0)],
            Pending::Adapt { .. } => vec![("what", vec!["provider", "section"], 0)],
        };
        Self {
            title: title.into(),
            path: path.to_string(),
            choices,
            field: 0,
            pending,
        }
    }

    /// The option chosen for `label`.
    pub fn chosen(&self, label: &str) -> Option<&'static str> {
        self.choices
            .iter()
            .find(|(l, _, _)| *l == label)
            .map(|(_, o, i)| o[*i])
    }

    fn cycle(&mut self, back: bool) {
        let Some((label, opts, i)) = self
            .field
            .checked_sub(1)
            .and_then(|c| self.choices.get_mut(c))
        else {
            return;
        };
        let old = opts[*i];
        let n = opts.len();
        *i = if back { (*i + n - 1) % n } else { (*i + 1) % n };
        let new = opts[*i];
        // The default path follows the format's extension.
        if *label == "format"
            && let Some(stem) = self.path.strip_suffix(&format!(".{old}"))
        {
            self.path = format!("{stem}.{new}");
        }
    }

    /// One key.
    pub fn key(&mut self, key: &KeyEvent) -> FormKey {
        let fields = self.choices.len() + 1;
        match key.code {
            KeyCode::Esc => return FormKey::Cancel,
            KeyCode::Enter => return FormKey::Submit,
            KeyCode::Tab | KeyCode::Down => self.field = (self.field + 1) % fields,
            KeyCode::BackTab | KeyCode::Up => self.field = (self.field + fields - 1) % fields,
            KeyCode::Left if self.field > 0 => self.cycle(true),
            KeyCode::Right | KeyCode::Char('t') if self.field > 0 => self.cycle(false),
            KeyCode::Backspace if self.field == 0 => {
                self.path.pop();
            }
            KeyCode::Char(c)
                if self.field == 0
                    && !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                    && !c.is_control() =>
            {
                self.path.push(c)
            }
            _ => {}
        }
        FormKey::Continue
    }

    /// A paste goes into the path (its first line).
    pub fn paste(&mut self, text: &str) {
        if self.field == 0 {
            self.path
                .push_str(text.lines().next().unwrap_or("").trim_end());
        }
    }

    /// The spec the choices make.
    pub fn spec(&self) -> ExportSpec {
        match &self.pending {
            Pending::Fixed(s) => s.clone(),
            Pending::DdbItems {
                table,
                keys,
                selected,
                filter,
                source,
            } => {
                let format = match self.chosen("format") {
                    Some("csv") => Format::Csv,
                    _ => Format::Jsonl,
                };
                let items = match self.chosen("items") {
                    Some("selected") => selected.clone().map(|i| vec![i]),
                    _ => None,
                };
                ExportSpec::DdbItems {
                    table: table.clone(),
                    keys: keys.clone(),
                    filter: if items.is_some() {
                        String::new()
                    } else {
                        filter.clone()
                    },
                    items,
                    format,
                    source: source.clone(),
                }
            }
            Pending::KvKeys { keys } => ExportSpec::KvKeys {
                keys: keys.clone(),
                format: match self.chosen("format") {
                    Some("jsonl") => Format::Jsonl,
                    _ => Format::Json,
                },
            },
            Pending::Adapt { provider, section } => ExportSpec::Text {
                text: match self.chosen("what") {
                    Some("section") => section.clone(),
                    _ => provider.clone(),
                },
            },
        }
    }

    /// Centred over `area`, cleared through `overlay::clear`.
    pub fn render(&self, frame: &mut Frame, area: Rect) {
        let w = (area.width * 7 / 10).clamp(52, 76).min(area.width);
        let h = (self.choices.len() as u16 + 4).min(area.height);
        let r = Rect {
            x: area.x + (area.width - w) / 2,
            y: area.y + (area.height - h) / 2,
            width: w,
            height: h,
        };
        kludge_tab_api::overlay::clear(frame, r);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(format!(
                " {} ",
                sanitize(&self.title, 0, w.saturating_sub(4) as usize)
            ))
            .border_style(Style::default().fg(Color::Cyan));
        let inner = block.inner(r);
        frame.render_widget(block, r);
        let iw = inner.width as usize;
        let focus = Style::default().add_modifier(Modifier::BOLD);
        let label = |i: usize, l: &str| {
            let st = if self.field == i {
                focus.fg(Color::Cyan)
            } else {
                Style::default().fg(Color::Gray)
            };
            Span::styled(format!("{l:<8}"), st)
        };
        let room = iw.saturating_sub(9);
        let shown = sanitize(
            &self.path,
            self.path
                .chars()
                .count()
                .saturating_sub(room.saturating_sub(1)),
            room,
        );
        if self.field == 0 {
            // The terminal cursor after the path (`label` is 8 cells).
            let col = 8 + Span::raw(shown.as_str()).width();
            kludge_tab_api::place_cursor_at_col(frame, inner, col);
        }
        let mut lines = vec![Line::from(vec![label(0, "path"), Span::raw(shown)])];
        for (c, (l, opts, chosen)) in self.choices.iter().enumerate() {
            let mut spans = vec![label(c + 1, l)];
            for (i, o) in opts.iter().enumerate() {
                if i == *chosen {
                    spans.push(Span::styled(
                        format!("< {o} >"),
                        Style::default().add_modifier(Modifier::REVERSED),
                    ));
                } else {
                    spans.push(Span::styled(
                        format!("  {o}  "),
                        Style::default().fg(Color::DarkGray),
                    ));
                }
                spans.push(Span::raw(" "));
            }
            lines.push(Line::from(spans));
        }
        let hint = if self.choices.is_empty() {
            " Enter export   Esc cancel"
        } else {
            " Enter export   Tab next   Left/Right choose   Esc cancel"
        };
        lines.push(Line::styled(
            sanitize(hint, 0, iw),
            Style::default().fg(Color::DarkGray),
        ));
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

/// A file-name-safe form of `s`.
pub fn file_name(s: &str) -> String {
    let n: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if n.trim_matches(['_', '.']).is_empty() {
        "export".into()
    } else {
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_quotes_and_columns() {
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(csv_field("plain"), "plain");
        let items = vec![
            obj(&[("pk", json!("a")), ("n", json!(1)), ("z", json!([1]))]),
            obj(&[("pk", json!("b,c")), ("m", Value::Null)]),
        ];
        let keys = vec![("pk".to_string(), "HASH".to_string())];
        assert_eq!(items_csv(&items, &keys), "pk,m,n,z\na,,1,[1]\n\"b,c\",,,\n");
    }

    #[test]
    fn chooser_cycles_and_follows_the_extension() {
        let mut f = ExportForm::new(
            "export users",
            "users.jsonl",
            Pending::DdbItems {
                table: "users".into(),
                keys: vec![],
                selected: Some(json!({"pk": {"S": "a"}})),
                filter: "x".into(),
                source: ItemSource::default(),
            },
        );
        let press = |f: &mut ExportForm, c: KeyCode| f.key(&KeyEvent::new(c, KeyModifiers::NONE));
        press(&mut f, KeyCode::Tab);
        press(&mut f, KeyCode::Right);
        assert_eq!(f.chosen("items"), Some("selected"));
        press(&mut f, KeyCode::Tab);
        press(&mut f, KeyCode::Right);
        assert_eq!(
            (f.chosen("format"), f.path.as_str()),
            (Some("csv"), "users.csv")
        );
        match f.spec() {
            ExportSpec::DdbItems {
                items: Some(i),
                format: Format::Csv,
                filter,
                ..
            } => assert!(i.len() == 1 && filter.is_empty()),
            other => panic!("{other:?}"),
        }
        assert_eq!(press(&mut f, KeyCode::Enter), FormKey::Submit);
        assert_eq!(file_name("a/b c:d"), "a_b_c_d");
    }
}
