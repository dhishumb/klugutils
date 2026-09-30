//! The property grid's model: rows over a `toml_edit::DocumentMut`, the
//! edits the grid makes to it, and the line lookups raw mode and the
//! validator's messages need. All pure — no I/O, no rendering.
//!
//! A row is addressed by a [`Path`] from the document root: `Key` steps
//! into a table (or names the value), `Index` picks one entry of an
//! array of tables. Paths stay valid across a re-parse of the same text,
//! which is what keeps folds and the cursor put across a reload.

use std::collections::HashSet;

use toml_edit::{ArrayOfTables, DocumentMut, ImDocument, Item, Key, Table, Value};

/// One step of a [`Path`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Seg {
    Key(String),
    Index(usize),
}

/// Where a row lives in the document.
pub type Path = Vec<Seg>;

/// What a row shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    /// `[a.b]`, or one `[[x]]` entry. Foldable.
    Table,
    /// A `[[x]]` group: the array of tables itself. Foldable.
    Tables,
    /// `key = value`.
    Value,
}

/// One grid row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub path: Path,
    pub depth: usize,
    pub kind: RowKind,
    /// `[a.b]`, `[[x]]`, `[[x]] 2`, or the key.
    pub label: String,
    /// The value as TOML, on one line (values only).
    pub value: String,
    /// `str int float bool arr tbl date`.
    pub ty: &'static str,
}

impl Row {
    /// True for rows that fold.
    pub fn foldable(&self) -> bool {
        matches!(self.kind, RowKind::Table | RowKind::Tables)
    }
}

/// The type tag of a value.
pub fn type_tag(v: &Value) -> &'static str {
    match v {
        Value::String(_) => "str",
        Value::Integer(_) => "int",
        Value::Float(_) => "float",
        Value::Boolean(_) => "bool",
        Value::Datetime(_) => "date",
        Value::Array(_) => "arr",
        Value::InlineTable(_) => "tbl",
    }
}

/// `v` as TOML without its decor (no surrounding space, no trailing
/// comment), folded onto one line.
pub fn value_repr(v: &Value) -> String {
    let mut v = v.clone();
    v.decor_mut().clear();
    let s = v.to_string();
    if s.contains('\n') {
        s.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        s
    }
}

/// What `y` puts on the clipboard: a string's content, anything else as
/// TOML.
pub fn yank_text(v: &Value) -> String {
    match v.as_str() {
        Some(s) => s.to_string(),
        None => value_repr(v),
    }
}

fn key_repr(k: &str) -> String {
    Key::new(k).display_repr().into_owned()
}

/// `a.b` for a path (array indices are skipped).
pub fn header(path: &[Seg]) -> String {
    path.iter()
        .filter_map(|s| match s {
            Seg::Key(k) => Some(key_repr(k)),
            Seg::Index(_) => None,
        })
        .collect::<Vec<_>>()
        .join(".")
}

/// `a.b` / `a.b[2].c` — a path as a person reads it (1-based entries).
pub fn describe(path: &[Seg]) -> String {
    let mut out = String::new();
    for s in path {
        match s {
            Seg::Key(k) => {
                if !out.is_empty() {
                    out.push('.');
                }
                out.push_str(&key_repr(k));
            }
            Seg::Index(i) => out.push_str(&format!("[{}]", i + 1)),
        }
    }
    if out.is_empty() {
        "(top level)".into()
    } else {
        out
    }
}

/// Every row of `doc`, in document order: a table's own values first,
/// then its sub-tables (by position), each followed by its children.
pub fn rows(doc: &DocumentMut) -> Vec<Row> {
    let mut out = Vec::new();
    walk(doc.as_table(), &mut Vec::new(), 0, &mut out);
    out
}

fn table_pos(item: &Item) -> usize {
    match item {
        Item::Table(t) => t.position().unwrap_or(0),
        Item::ArrayOfTables(a) => a.get(0).and_then(Table::position).unwrap_or(0),
        _ => 0,
    }
}

fn walk(t: &Table, path: &mut Path, depth: usize, out: &mut Vec<Row>) {
    for (k, item) in t.iter() {
        if let Item::Value(v) = item {
            path.push(Seg::Key(k.to_string()));
            out.push(Row {
                path: path.clone(),
                depth,
                kind: RowKind::Value,
                label: key_repr(k),
                value: value_repr(v),
                ty: type_tag(v),
            });
            path.pop();
        }
    }
    let mut subs: Vec<(&str, &Item)> = t
        .iter()
        .filter(|(_, i)| i.is_table() || i.is_array_of_tables())
        .collect();
    subs.sort_by_key(|(_, i)| table_pos(i));
    for (k, item) in subs {
        path.push(Seg::Key(k.to_string()));
        match item {
            Item::Table(tt) => {
                out.push(Row {
                    path: path.clone(),
                    depth,
                    kind: RowKind::Table,
                    label: format!("[{}]", header(path)),
                    value: String::new(),
                    ty: "tbl",
                });
                walk(tt, path, depth + 1, out);
            }
            Item::ArrayOfTables(a) => {
                let name = header(path);
                out.push(Row {
                    path: path.clone(),
                    depth,
                    kind: RowKind::Tables,
                    label: format!("[[{name}]]"),
                    value: match a.len() {
                        1 => "1 entry".to_string(),
                        n => format!("{n} entries"),
                    },
                    ty: "arr",
                });
                for (i, tt) in a.iter().enumerate() {
                    path.push(Seg::Index(i));
                    out.push(Row {
                        path: path.clone(),
                        depth: depth + 1,
                        kind: RowKind::Table,
                        label: format!("[[{name}]] {}", i + 1),
                        value: String::new(),
                        ty: "tbl",
                    });
                    walk(tt, path, depth + 2, out);
                    path.pop();
                }
            }
            _ => {}
        }
        path.pop();
    }
}

fn is_under(path: &[Seg], parent: &[Seg]) -> bool {
    path.len() > parent.len() && path.starts_with(parent)
}

/// Indices of the rows to show. With a `filter` (case-insensitive, keys
/// and values) every match shows with its enclosing tables, folds or
/// not; without one, rows under a folded table are hidden.
pub fn visible(rows: &[Row], folded: &HashSet<Path>, filter: &str) -> Vec<usize> {
    let q = filter.trim().to_lowercase();
    if q.is_empty() {
        return rows
            .iter()
            .enumerate()
            .filter(|(_, r)| !folded.iter().any(|f| is_under(&r.path, f)))
            .map(|(i, _)| i)
            .collect();
    }
    let hits: Vec<&Path> = rows
        .iter()
        .filter(|r| r.label.to_lowercase().contains(&q) || r.value.to_lowercase().contains(&q))
        .map(|r| &r.path)
        .collect();
    rows.iter()
        .enumerate()
        .filter(|(_, r)| hits.iter().any(|h| **h == r.path || is_under(h, &r.path)))
        .map(|(i, _)| i)
        .collect()
}

/// The table a new property goes into for a row: the table itself, or
/// the value's parent. `None` for a `[[x]]` group (pick an entry).
pub fn owning_table(row: Option<&Row>) -> Option<Path> {
    match row {
        None => Some(Vec::new()),
        Some(r) => match r.kind {
            RowKind::Table => Some(r.path.clone()),
            RowKind::Value => Some(r.path[..r.path.len() - 1].to_vec()),
            RowKind::Tables => None,
        },
    }
}

/// The table at `path` (root for an empty path).
pub fn table_mut<'a>(doc: &'a mut DocumentMut, path: &[Seg]) -> Option<&'a mut Table> {
    let mut t = doc.as_table_mut();
    let mut i = 0;
    while i < path.len() {
        let Seg::Key(k) = &path[i] else {
            return None;
        };
        match t.get_mut(k)? {
            Item::Table(tt) => {
                t = tt;
                i += 1;
            }
            Item::ArrayOfTables(a) => {
                let Some(Seg::Index(n)) = path.get(i + 1) else {
                    return None;
                };
                t = a.get_mut(*n)?;
                i += 2;
            }
            _ => return None,
        }
    }
    Some(t)
}

fn table_ref<'a>(root: &'a Table, path: &[Seg]) -> Option<&'a Table> {
    let mut t = root;
    let mut i = 0;
    while i < path.len() {
        let Seg::Key(k) = &path[i] else {
            return None;
        };
        match t.get(k)? {
            Item::Table(tt) => {
                t = tt;
                i += 1;
            }
            Item::ArrayOfTables(a) => {
                let Some(Seg::Index(n)) = path.get(i + 1) else {
                    return None;
                };
                t = a.get(*n)?;
                i += 2;
            }
            _ => return None,
        }
    }
    Some(t)
}

fn split_last(path: &[Seg]) -> Option<(&[Seg], &str)> {
    match path.split_last()? {
        (Seg::Key(k), parent) => Some((parent, k.as_str())),
        _ => None,
    }
}

/// The value at `path`, if it is one.
pub fn value_at<'a>(doc: &'a DocumentMut, path: &[Seg]) -> Option<&'a Value> {
    let (parent, k) = split_last(path)?;
    table_ref(doc.as_table(), parent)?.get(k)?.as_value()
}

/// Parse `text` as a TOML value (`4`, `true`, `"x"`, `[1, 2]`). Anything
/// that isn't one is kept as a string; the second half says so.
pub fn parse_value(text: &str) -> (Value, Option<&'static str>) {
    let t = text.trim();
    match t.parse::<Value>() {
        Ok(v) => (v, None),
        Err(_) => (Value::from(t), Some("not a TOML value: stored as a string")),
    }
}

/// Replace the value at `path`, keeping the old one's decor (spacing and
/// a trailing comment), so only that value's text changes.
pub fn set_value(doc: &mut DocumentMut, path: &[Seg], mut new: Value) -> Result<(), String> {
    let (parent, k) = split_last(path).ok_or("not a value")?;
    let t = table_mut(doc, parent).ok_or("no such table")?;
    match t.get_mut(k) {
        Some(Item::Value(old)) => {
            *new.decor_mut() = old.decor().clone();
            *old = new;
            Ok(())
        }
        _ => Err(format!("{} is not a value", describe(path))),
    }
}

/// Add `key = v` to the table at `table`. Refuses an existing key.
pub fn insert_value(
    doc: &mut DocumentMut,
    table: &[Seg],
    key: &str,
    v: Value,
) -> Result<Path, String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("empty key".into());
    }
    let t = table_mut(doc, table).ok_or("no such table")?;
    if t.contains_key(key) {
        return Err(format!("`{key}` already exists here"));
    }
    t.insert(key, Item::Value(v));
    let mut p = table.to_vec();
    p.push(Seg::Key(key.to_string()));
    Ok(p)
}

/// Add table `name` (dotted: `a.b`, quoted keys allowed) from the root.
/// Missing parents are created implicit (no header of their own).
pub fn insert_table(doc: &mut DocumentMut, name: &str) -> Result<Path, String> {
    let keys =
        Key::parse(name.trim()).map_err(|_| format!("`{}` is not a table name", name.trim()))?;
    let Some((last, parents)) = keys.split_last() else {
        return Err("empty table name".into());
    };
    let mut t = doc.as_table_mut();
    let mut path = Vec::new();
    for k in parents {
        let k = k.get();
        path.push(Seg::Key(k.to_string()));
        if !t.contains_key(k) {
            let mut nt = Table::new();
            nt.set_implicit(true);
            t.insert(k, Item::Table(nt));
        }
        t = t
            .get_mut(k)
            .and_then(Item::as_table_mut)
            .ok_or_else(|| format!("`{}` is not a table", describe(&path)))?;
    }
    let k = last.get();
    path.push(Seg::Key(k.to_string()));
    if t.contains_key(k) {
        return Err(format!("`{}` already exists", describe(&path)));
    }
    t.insert(k, Item::Table(Table::new()));
    Ok(path)
}

/// Remove whatever is at `path`: a value, a table, a `[[x]]` group or one
/// entry of it (an emptied group goes too).
pub fn remove(doc: &mut DocumentMut, path: &[Seg]) -> Result<(), String> {
    match path.split_last() {
        Some((Seg::Key(k), parent)) => {
            let t = table_mut(doc, parent).ok_or("no such table")?;
            t.remove(k)
                .map(|_| ())
                .ok_or_else(|| format!("{} is gone", describe(path)))
        }
        Some((Seg::Index(i), group)) => {
            let (parent, k) = split_last(group).ok_or("bad path")?;
            let t = table_mut(doc, parent).ok_or("no such table")?;
            let a = t
                .get_mut(k)
                .and_then(Item::as_array_of_tables_mut)
                .ok_or("not an array of tables")?;
            if *i >= a.len() {
                return Err(format!("{} is gone", describe(path)));
            }
            a.remove(*i);
            if a.is_empty() {
                t.remove(k);
            }
            Ok(())
        }
        None => Err("nothing to delete".into()),
    }
}

/// The table (or `[[x]]` group, or one entry) at `path` as TOML text
/// with its full headers and every sub-table - what `y` on a table row
/// puts on the clipboard. `None` when `path` isn't a table.
pub fn yank_table(doc: &DocumentMut, path: &[Seg]) -> Option<String> {
    if path.is_empty() {
        return Some(doc.to_string());
    }
    let mut out = DocumentMut::new();
    let mut src = doc.as_table();
    let mut dst = out.as_table_mut();
    let mut i = 0;
    while i < path.len() {
        let Seg::Key(k) = &path[i] else {
            return None;
        };
        let last = i + 1 == path.len();
        match src.get(k)? {
            Item::Table(t) if last => {
                dst.insert(k, Item::Table(t.clone()));
                break;
            }
            Item::Table(t) => {
                let mut nt = Table::new();
                nt.set_implicit(true);
                dst.insert(k, Item::Table(nt));
                dst = dst.get_mut(k)?.as_table_mut()?;
                src = t;
                i += 1;
            }
            Item::ArrayOfTables(a) if last => {
                dst.insert(k, Item::ArrayOfTables(a.clone()));
                break;
            }
            Item::ArrayOfTables(a) => {
                let Some(Seg::Index(n)) = path.get(i + 1) else {
                    return None;
                };
                let entry = a.get(*n)?;
                let mut na = ArrayOfTables::new();
                if i + 2 == path.len() {
                    na.push(entry.clone());
                    dst.insert(k, Item::ArrayOfTables(na));
                    break;
                }
                // Deeper: the entry's header, holding just the chain.
                na.push(Table::new());
                dst.insert(k, Item::ArrayOfTables(na));
                dst = dst.get_mut(k)?.as_array_of_tables_mut()?.get_mut(0)?;
                src = entry;
                i += 2;
            }
            _ => return None,
        }
    }
    Some(out.to_string().trim_start().to_string())
}

/// What a fragment paste did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PasteCounts {
    /// Values in the fragment (leaves; a `[[x]]` group's included).
    pub keys: usize,
    /// Of those, the ones that overwrote something already there.
    pub replaced: usize,
}

/// `t` without document positions, so a pasted table is written after
/// the table it lands in rather than at its old place in the fragment.
fn fresh(t: &Table) -> Table {
    let mut n = Table::new();
    n.set_implicit(t.is_implicit());
    n.set_dotted(t.is_dotted());
    *n.decor_mut() = t.decor().clone();
    for (k, item) in t.iter() {
        let item = match item {
            Item::Table(s) => Item::Table(fresh(s)),
            Item::ArrayOfTables(a) => Item::ArrayOfTables(fresh_aot(a)),
            other => other.clone(),
        };
        match t.key(k) {
            Some(key) => {
                n.insert_formatted(key, item);
            }
            None => {
                n.insert(k, item);
            }
        }
    }
    n
}

fn fresh_aot(a: &ArrayOfTables) -> ArrayOfTables {
    let mut n = ArrayOfTables::new();
    for t in a.iter() {
        n.push(fresh(t));
    }
    n
}

fn leaves(t: &Table) -> usize {
    t.iter()
        .map(|(_, item)| match item {
            Item::Value(_) => 1,
            Item::Table(s) => leaves(s),
            Item::ArrayOfTables(a) => a.iter().map(leaves).sum(),
            Item::None => 0,
        })
        .sum()
}

fn merge_into(dst: &mut Table, src: &Table, c: &mut PasteCounts) {
    for (k, item) in src.iter() {
        match item {
            Item::None => {}
            Item::Value(v) => {
                c.keys += 1;
                match dst.get_mut(k) {
                    Some(Item::Value(old)) => {
                        c.replaced += 1;
                        let mut nv = v.clone();
                        *nv.decor_mut() = old.decor().clone();
                        *old = nv;
                    }
                    Some(other) => {
                        c.replaced += 1;
                        *other = Item::Value(v.clone());
                    }
                    None => {
                        dst.insert(k, Item::Value(v.clone()));
                    }
                }
            }
            Item::Table(t) => match dst.get_mut(k) {
                Some(Item::Table(dt)) => merge_into(dt, t, c),
                Some(other) => {
                    let n = leaves(t);
                    c.keys += n;
                    c.replaced += n.max(1);
                    *other = Item::Table(fresh(t));
                }
                None => {
                    c.keys += leaves(t);
                    dst.insert(k, Item::Table(fresh(t)));
                }
            },
            Item::ArrayOfTables(a) => {
                let n: usize = a.iter().map(leaves).sum();
                c.keys += n;
                if dst.contains_key(k) {
                    c.replaced += n;
                }
                dst.insert(k, Item::ArrayOfTables(fresh_aot(a)));
            }
        }
    }
}

/// Merge the TOML fragment `text` into the table at `table`: keys
/// overwrite, new keys are added, sub-tables merge, a `[[x]]` group is
/// replaced whole. A fragment written with its headers from the root
/// (what `y` on a table row yanks: `[editor]` ...) lands where it names
/// when that is `table`; one without is relative to `table`. A fragment
/// that doesn't parse is refused as `line N: <error>`.
pub fn merge_fragment(
    doc: &mut DocumentMut,
    table: &[Seg],
    text: &str,
) -> Result<PasteCounts, String> {
    let frag: DocumentMut = text
        .parse()
        .map_err(|e: toml_edit::TomlError| locate_error(text, &e.to_string()))?;
    // Rooted at the cursor's table? Follow the fragment's single-key
    // chain along `table`.
    let mut cur = frag.as_table();
    let mut i = 0;
    while i < table.len() {
        let Seg::Key(k) = &table[i] else { break };
        if cur.len() != 1 {
            break;
        }
        match cur.get(k) {
            Some(Item::Table(t)) => {
                cur = t;
                i += 1;
            }
            Some(Item::ArrayOfTables(a))
                if a.len() == 1 && matches!(table.get(i + 1), Some(Seg::Index(_))) =>
            {
                cur = a.get(0).expect("one entry");
                i += 2;
            }
            _ => break,
        }
    }
    if i != 0 && i < table.len() {
        return Err(format!(
            "the clipboard is rooted at [{}], not [{}] - paste it on that row",
            header(&table[..i]),
            header(table)
        ));
    }
    let src = if i == 0 { frag.as_table() } else { cur };
    let dst = table_mut(doc, table).ok_or("no such table")?;
    let mut c = PasteCounts::default();
    merge_into(dst, src, &mut c);
    Ok(c)
}

fn line_at(text: &str, offset: usize) -> usize {
    text.as_bytes()[..offset.min(text.len())]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
        + 1
}

/// The 1-based line `path` starts on in `text` (a table's header, a
/// value's key). `None` when the text doesn't parse or has no such path.
pub fn line_of(text: &str, path: &[Seg]) -> Option<usize> {
    let doc = ImDocument::parse(text.to_string()).ok()?;
    let span = match path.split_last()? {
        (Seg::Index(i), group) => {
            let (parent, k) = split_last(group)?;
            let a = table_ref(doc.as_table(), parent)?
                .get(k)?
                .as_array_of_tables()?;
            a.get(*i)?.span()?
        }
        (Seg::Key(k), parent) => {
            let (key, item) = table_ref(doc.as_table(), parent)?.get_key_value(k)?;
            let own = match item {
                Item::Table(t) => t.span(),
                Item::ArrayOfTables(a) => a.get(0).and_then(Table::span),
                _ => None,
            };
            own.or_else(|| key.span())?
        }
    };
    Some(line_at(text, span.start))
}

/// Where a validator's error points, and what it says, as `line N:
/// <message>`. The line comes from the message (`at line N`) or, for a
/// type error naming a key path (``in `editor.tab_width` ``), from that
/// key's place in `text`.
pub fn locate_error(text: &str, msg: &str) -> String {
    let line = msg_line(msg).or_else(|| {
        let path = backticked_path(msg)?;
        line_of(text, &path)
    });
    let what = msg
        .lines()
        .map(str::trim)
        .find(|l| {
            !l.is_empty()
                && !l.starts_with("TOML parse error")
                && !l.starts_with('|')
                && !l.contains(" | ")
                && !l.starts_with("in `")
                && !l.chars().all(|c| c == '^' || c == ' ')
        })
        .unwrap_or(msg.trim());
    match line {
        Some(n) => format!("line {n}: {what}"),
        None => what.to_string(),
    }
}

fn msg_line(msg: &str) -> Option<usize> {
    let at = msg.find("line ")?;
    let digits: String = msg[at + 5..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

fn backticked_path(msg: &str) -> Option<Path> {
    let start = msg.find("in `")? + 4;
    let rest = &msg[start..];
    let end = rest.find('`')?;
    let dotted = &rest[..end];
    let mut out = Vec::new();
    for part in dotted.split('.') {
        // `agents[0]` style indices, if a deserializer ever names one.
        match part.find('[') {
            Some(b) => {
                out.push(Seg::Key(part[..b].to_string()));
                let n: usize = part[b + 1..].trim_end_matches(']').parse().ok()?;
                out.push(Seg::Index(n));
            }
            None => out.push(Seg::Key(part.to_string())),
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "# top comment\ntitle = \"x\" # trailing\n\n[editor]\n# the width\ntab_width = 2  # two\nwrap = true\n\n[editor.sub]\nk = 1.5\n\n[ui]\ncolors = [1, 2]\ninline = { a = 1 }\n\n[[agents]]\nname = \"a\"\n\n[[agents]]\nname = \"b\"\n";

    fn doc() -> DocumentMut {
        DOC.parse().unwrap()
    }

    fn k(s: &str) -> Seg {
        Seg::Key(s.into())
    }

    #[test]
    fn rows_follow_the_document_with_types() {
        let r = rows(&doc());
        let labels: Vec<(&str, usize, &str)> = r
            .iter()
            .map(|r| (r.label.as_str(), r.depth, r.ty))
            .collect();
        assert_eq!(
            labels,
            vec![
                ("title", 0, "str"),
                ("[editor]", 0, "tbl"),
                ("tab_width", 1, "int"),
                ("wrap", 1, "bool"),
                ("[editor.sub]", 1, "tbl"),
                ("k", 2, "float"),
                ("[ui]", 0, "tbl"),
                ("colors", 1, "arr"),
                ("inline", 1, "tbl"),
                ("[[agents]]", 0, "arr"),
                ("[[agents]] 1", 1, "tbl"),
                ("name", 2, "str"),
                ("[[agents]] 2", 1, "tbl"),
                ("name", 2, "str"),
            ]
        );
        assert_eq!(r[0].value, "\"x\"", "no decor, no trailing comment");
        assert_eq!(r[2].value, "2");
        assert_eq!(r[13].path, vec![k("agents"), Seg::Index(1), k("name")]);
    }

    #[test]
    fn folding_a_table_hides_its_keys_and_nested_tables() {
        let r = rows(&doc());
        let mut folded = HashSet::new();
        folded.insert(vec![k("editor")]);
        let shown: Vec<&str> = visible(&r, &folded, "")
            .into_iter()
            .map(|i| r[i].label.as_str())
            .collect();
        assert!(shown.contains(&"[editor]"), "the header stays");
        assert!(
            !shown.contains(&"tab_width")
                && !shown.contains(&"[editor.sub]")
                && !shown.contains(&"k")
        );
        assert!(shown.contains(&"[ui]"));
    }

    #[test]
    fn the_filter_matches_values_and_keeps_their_tables() {
        let r = rows(&doc());
        let mut folded = HashSet::new();
        folded.insert(vec![k("agents")]);
        let shown: Vec<&str> = visible(&r, &folded, "\"B\"")
            .into_iter()
            .map(|i| r[i].label.as_str())
            .collect();
        assert_eq!(
            shown,
            vec!["[[agents]]", "[[agents]] 2", "name"],
            "a value match, through a fold"
        );
        let by_key: Vec<&str> = visible(&r, &HashSet::new(), "WIDTH")
            .into_iter()
            .map(|i| r[i].label.as_str())
            .collect();
        assert_eq!(by_key, vec!["[editor]", "tab_width"]);
    }

    #[test]
    fn set_value_changes_only_that_value() {
        let mut d = doc();
        let (v, note) = parse_value("4");
        assert!(note.is_none());
        set_value(&mut d, &[k("editor"), k("tab_width")], v).unwrap();
        let out = d.to_string();
        assert_eq!(
            out,
            DOC.replace("tab_width = 2  # two", "tab_width = 4  # two")
        );
        assert_eq!(
            value_at(&d, &[k("editor"), k("tab_width")]).map(type_tag),
            Some("int")
        );
    }

    #[test]
    fn parse_value_types_and_falls_back_to_a_string() {
        assert_eq!(type_tag(&parse_value("true").0), "bool");
        assert_eq!(type_tag(&parse_value("[1, 2]").0), "arr");
        assert_eq!(type_tag(&parse_value("\"x\"").0), "str");
        assert_eq!(type_tag(&parse_value("1979-05-27").0), "date");
        let (v, note) = parse_value("bar baz");
        assert_eq!(v.as_str(), Some("bar baz"));
        assert!(note.is_some());
    }

    #[test]
    fn insert_and_remove_values_and_tables() {
        let mut d = doc();
        let p = insert_value(&mut d, &[k("editor")], "foo", parse_value("\"bar\"").0).unwrap();
        assert!(insert_value(&mut d, &[k("editor")], "foo", Value::from(1)).is_err());
        assert!(
            d.to_string().contains("wrap = true\nfoo = \"bar\"\n"),
            "{}",
            d
        );
        remove(&mut d, &p).unwrap();
        assert_eq!(d.to_string(), DOC);

        let t = insert_table(&mut d, "new.sub").unwrap();
        assert_eq!(t, vec![k("new"), k("sub")]);
        insert_value(&mut d, &t, "x", Value::from(1)).unwrap();
        assert!(d.to_string().ends_with("[new.sub]\nx = 1\n"), "{}", d);
        assert!(insert_table(&mut d, "new.sub").is_err());
        remove(&mut d, &[k("new")]).unwrap();
        assert_eq!(d.to_string(), DOC);

        remove(&mut d, &[k("agents"), Seg::Index(0)]).unwrap();
        assert!(!d.to_string().contains("\"a\""));
        remove(&mut d, &[k("agents"), Seg::Index(0)]).unwrap();
        assert!(
            !d.to_string().contains("[[agents]]"),
            "an emptied group goes"
        );
    }

    #[test]
    fn yank_table_writes_headers_and_sub_tables() {
        let d = doc();
        let ed = yank_table(&d, &[k("editor")]).unwrap();
        assert!(ed.starts_with("[editor]\n"), "{ed}");
        assert!(
            ed.contains("tab_width = 2  # two") && ed.contains("[editor.sub]\nk = 1.5"),
            "{ed}"
        );
        assert!(!ed.contains("[ui]") && !ed.contains("title"), "{ed}");
        let sub = yank_table(&d, &[k("editor"), k("sub")]).unwrap();
        assert_eq!(sub.trim(), "[editor.sub]\nk = 1.5");
        let one = yank_table(&d, &[k("agents"), Seg::Index(1)]).unwrap();
        assert_eq!(one.trim(), "[[agents]]\nname = \"b\"");
        let all = yank_table(&d, &[k("agents")]).unwrap();
        assert_eq!(all.matches("[[agents]]").count(), 2, "{all}");
        assert!(
            yank_table(&d, &[k("title")]).is_none(),
            "a value is not a table"
        );
        // Every yank parses back.
        for t in [ed, sub, one, all] {
            t.parse::<DocumentMut>().unwrap();
        }
    }

    #[test]
    fn a_fragment_merges_under_the_table() {
        let mut d = doc();
        // Relative: keys overwrite, new keys and tables are added.
        let c = merge_fragment(
            &mut d,
            &[k("editor")],
            "tab_width = 8\nnew_key = true\n[sub]\nk = 2.5\nj = 1\n[fresh]\nx = 1\n",
        )
        .unwrap();
        assert_eq!(
            c,
            PasteCounts {
                keys: 5,
                replaced: 2
            }
        );
        let t = d.to_string();
        assert!(
            t.contains("tab_width = 8  # two"),
            "the old decor stays: {t}"
        );
        assert!(t.contains("new_key = true"));
        assert!(t.contains("[editor.sub]\nk = 2.5\nj = 1"), "{t}");
        assert!(t.contains("[editor.fresh]\nx = 1"), "{t}");
        assert!(
            t.find("[editor.fresh]").unwrap() < t.find("[ui]").unwrap(),
            "a new table lands with its parent, not at the end: {t}"
        );
        assert!(t.contains("wrap = true"), "keys the fragment lacks stay");
        t.parse::<DocumentMut>().unwrap();

        // Rooted: a yanked `[editor]` pasted back on `[editor]`.
        let mut d = doc();
        let y = yank_table(&d, &[k("editor")])
            .unwrap()
            .replace("= 2", "= 3");
        let c = merge_fragment(&mut d, &[k("editor")], &y).unwrap();
        assert_eq!(
            c,
            PasteCounts {
                keys: 3,
                replaced: 3
            }
        );
        assert!(d.to_string().contains("tab_width = 3"));
        assert!(!d.to_string().contains("[editor.editor]"));
        // Rooted elsewhere: refused.
        let mut d = doc();
        let e = merge_fragment(&mut d, &[k("editor"), k("sub")], "[editor]\nx = 1\n").unwrap_err();
        assert!(e.contains("rooted at [editor]"), "{e}");
        // Does not parse: the line.
        let e = merge_fragment(&mut d, &[k("ui")], "a = 1\nb = = 2\n").unwrap_err();
        assert!(e.starts_with("line 2:"), "{e}");
        assert_eq!(d.to_string(), DOC, "a refused paste changes nothing");
        // An [[x]] entry on its row.
        let mut d = doc();
        let c = merge_fragment(
            &mut d,
            &[k("agents"), Seg::Index(0)],
            "[[agents]]\nname = \"z\"\n",
        )
        .unwrap();
        assert_eq!(c.replaced, 1);
        assert!(d.to_string().contains("name = \"z\""));
    }

    #[test]
    fn lines_of_paths() {
        assert_eq!(line_of(DOC, &[k("title")]), Some(2));
        assert_eq!(line_of(DOC, &[k("editor")]), Some(4));
        assert_eq!(line_of(DOC, &[k("editor"), k("tab_width")]), Some(6));
        assert_eq!(line_of(DOC, &[k("ui"), k("colors")]), Some(13));
        assert_eq!(line_of(DOC, &[k("agents"), Seg::Index(1)]), Some(19));
        assert_eq!(line_of(DOC, &[k("nope")]), None);
    }

    #[test]
    fn errors_name_their_line() {
        let text = "[editor]\ntab_width = \"x\"\n";
        let typed = "invalid type: string \"x\", expected usize\nin `editor.tab_width`\n";
        assert_eq!(
            locate_error(text, typed),
            "line 2: invalid type: string \"x\", expected usize"
        );
        let syntax = toml_edit::DocumentMut::from_str_err("[editor\n");
        assert!(
            locate_error("[editor\n", &syntax).starts_with("line 1: "),
            "{syntax}"
        );
        assert_eq!(locate_error("", "just words"), "just words");
    }

    trait ErrText {
        fn from_str_err(s: &str) -> String;
    }
    impl ErrText for DocumentMut {
        fn from_str_err(s: &str) -> String {
            s.parse::<DocumentMut>().unwrap_err().to_string()
        }
    }
}
