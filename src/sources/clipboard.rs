//! The clipboard as a source: the store's items and secrets in four
//! sections, `TEXT · MEDIA · PINNED · SECRETS`. Its rows and what Enter
//! does are exactly the panel's pre-3.4 behaviour; the ⌘ chords stay in
//! `app.rs` and fire only while this source is open.
//!
//! A secret's detail view (3.8.0, `Ctrl+o`): its value, fetched from the
//! keychain on a thread, masked until `Ctrl+e`, dropped when the view
//! closes.
//!
//! A text item's (3.21.0, `Ctrl+o`, id `ITEM_VIEW | id`): the item read-
//! only, JSON pretty and coloured as HTTP's bodies are (`TextView`).
//! Display only: what is stored and what Enter pastes stay as they are.

use std::sync::{Arc, Mutex};

use super::{Action, Body, Detail, Source, SourceId, Span, TextView, Waker};
use crate::app::Row;
use crate::store::{self, Item, Kind, Snapshot};

/// The secret a detail view shows, while it is open.
struct SecretView {
    id: u64,
    label: String,
    /// None while the keychain answers.
    value: Arc<Mutex<Option<Result<String, String>>>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    /// Text items, pinned and not, newest first; pinned ones are marked.
    Text,
    /// Images and files (documents, folders), newest first; pinned marked.
    Media,
    /// Pinned items of every kind.
    Pinned,
    Secrets,
}

impl Tab {
    /// The tab for section `i` (`SECTIONS` order).
    pub fn from_index(i: usize) -> Tab {
        match i {
            1 => Tab::Media,
            2 => Tab::Pinned,
            3 => Tab::Secrets,
            _ => Tab::Text,
        }
    }

    /// Does this tab list `item`? (Secrets lists none; they are not items.)
    pub fn lists(self, item: &Item) -> bool {
        match self {
            Tab::Text => !item.kind.is_media(),
            Tab::Media => item.kind.is_media(),
            Tab::Pinned => item.pinned,
            Tab::Secrets => false,
        }
    }
}

/// The tab strip, in `Tab::from_index` order.
const SECTIONS: [&str; 4] = ["TEXT", "MEDIA", "PINNED", "SECRETS"];

/// The panel's copy of the store (`app.rs` refreshes it when
/// `store::generation` moves).
/// A text item's view id: the item's id with this bit (a secret's view
/// is its id alone).
pub const ITEM_VIEW: u64 = 1 << 62;

#[derive(Default)]
pub struct ClipboardSource {
    pub snap: Snapshot,
    view: Option<SecretView>,
    /// The text item a view shows (3.21.0).
    text: Option<TextView>,
}

impl ClipboardSource {
    #[cfg(test)]
    pub fn new(snap: Snapshot) -> ClipboardSource {
        ClipboardSource {
            snap,
            view: None,
            text: None,
        }
    }

    /// The secret view of `id` with `value` already fetched (tests).
    #[cfg(test)]
    pub fn view_with(&mut self, id: u64, label: &str, value: &str) {
        self.view = Some(SecretView {
            id,
            label: label.into(),
            value: Arc::new(Mutex::new(Some(Ok(value.into())))),
        });
    }

    /// Whether a secret's value is held (its view is open).
    #[cfg(test)]
    pub fn holds_secret(&self) -> bool {
        self.view.is_some()
    }

    /// Items (or secrets) a section holds before any search, for its
    /// empty-list message.
    pub fn total(&self, tab: Tab) -> usize {
        match tab {
            Tab::Secrets => self.snap.secrets.len(),
            tab => self.snap.items.iter().filter(|e| tab.lists(e)).count(),
        }
    }
}

impl Source for ClipboardSource {
    fn id(&self) -> SourceId {
        SourceId::Clipboard
    }

    fn name(&self) -> &str {
        "Clipboard"
    }

    fn sections(&self) -> &[&str] {
        &SECTIONS
    }

    fn rows(&self, section: usize, query: &str) -> Vec<Row> {
        let q = query.trim().to_lowercase();
        let matches = |t: &str| super::matches(t, &q);
        // Text content, labels and file basenames are searchable.
        let item_matches = |e: &Item| {
            e.label.as_deref().is_some_and(matches)
                || match &e.kind {
                    Kind::Text(t) => matches(t),
                    Kind::Files(f) => {
                        q.is_empty() || store::basenames(f).iter().any(|b| matches(b))
                    }
                    Kind::Image { .. } => q.is_empty(),
                }
        };
        let tab = Tab::from_index(section);
        match tab {
            Tab::Text | Tab::Media | Tab::Pinned => self
                .snap
                .items
                .iter()
                .filter(|e| tab.lists(e) && item_matches(e))
                .cloned()
                .map(Row::Item)
                .collect(),
            Tab::Secrets => self
                .snap
                .secrets
                .iter()
                .filter(|s| matches(&s.label))
                .cloned()
                .map(Row::Secret)
                .collect(),
        }
    }

    fn detail(&self, id: u64) -> Option<Detail> {
        if id & ITEM_VIEW != 0 {
            return self
                .text
                .as_ref()
                .filter(|t| t.id == id)
                .map(TextView::detail);
        }
        let v = self.view.as_ref().filter(|v| v.id == id)?;
        let body = match &*v.value.lock().unwrap_or_else(|e| e.into_inner()) {
            None => Body::Loading,
            Some(Ok(value)) => Body::Rich {
                spans: vec![Span::secret(value.clone())],
                truncated: false,
                run: None,
            },
            Some(Err(e)) => Body::Failed(format!("the keychain did not give it: {e}")),
        };
        Some(Detail {
            title: v.label.clone(),
            body,
        })
    }

    fn open_detail(&mut self, id: u64, wake: &Waker) {
        if id & ITEM_VIEW != 0 {
            if self.text.as_ref().is_none_or(|t| t.id != id) {
                self.text = self.snap.items.iter().find_map(|e| match &e.kind {
                    Kind::Text(t) if e.id == id & !ITEM_VIEW => {
                        let title = e.label.clone().unwrap_or_else(|| "Clipboard item".into());
                        Some(TextView::new(id, title, t))
                    }
                    _ => None,
                });
            }
            return;
        }
        if self.view.as_ref().is_some_and(|v| v.id == id) {
            return;
        }
        let Some(r) = self.snap.secrets.iter().find(|s| s.id == id).cloned() else {
            return;
        };
        let value = Arc::new(Mutex::new(None));
        self.view = Some(SecretView {
            id,
            label: r.label.clone(),
            value: value.clone(),
        });
        let wake = wake.clone();
        std::thread::spawn(move || {
            let got = store::fetch_secret(&r);
            if let Err(e) = &got {
                say!("secret fetch failed: {e}");
            }
            *value.lock().unwrap_or_else(|e| e.into_inner()) = Some(got);
            wake();
        });
    }

    fn close_detail(&mut self, id: u64) {
        if self.view.as_ref().is_some_and(|v| v.id == id) {
            self.view = None;
        }
        if self.text.as_ref().is_some_and(|t| t.id == id) {
            self.text = None;
        }
    }

    /// A text item's view copies the item as stored (`Ctrl+c`).
    fn copy_detail(&mut self, id: u64, _wake: &Waker) -> Option<String> {
        self.text
            .as_ref()
            .filter(|t| t.id == id)
            .map(|t| t.copy(false))
    }

    fn copy_pretty(&mut self, id: u64) -> Option<String> {
        self.text
            .as_ref()
            .filter(|t| t.id == id && t.json.is_some())
            .map(|t| t.copy(true))
    }

    fn activate(&self, row: &Row) -> Action {
        match row {
            Row::Item(_) | Row::Secret(_) => Action::Paste,
            _ => Action::Nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::SystemTime;

    fn item(kind: Kind, pinned: bool) -> Item {
        Item {
            id: 1,
            kind,
            captured_at: SystemTime::UNIX_EPOCH,
            label: None,
            slot: None,
            pinned,
        }
    }

    #[test]
    fn tabs_split_text_from_media_and_round_trip_their_index() {
        let text = item(Kind::Text(Arc::from("hi")), false);
        let files = item(Kind::Files(vec![PathBuf::from("/a")]), true);
        let image = item(
            Kind::Image {
                w: 1,
                h: 1,
                png: PathBuf::from("blobs/1.png"),
                len: 1,
                hash: 1,
            },
            false,
        );
        assert!(Tab::Text.lists(&text) && !Tab::Text.lists(&files) && !Tab::Text.lists(&image));
        assert!(!Tab::Media.lists(&text) && Tab::Media.lists(&files) && Tab::Media.lists(&image));
        assert!(Tab::Pinned.lists(&files) && !Tab::Pinned.lists(&text));
        assert!(!Tab::Secrets.lists(&files));
        let tabs: Vec<Tab> = (0..SECTIONS.len()).map(Tab::from_index).collect();
        assert_eq!(tabs, [Tab::Text, Tab::Media, Tab::Pinned, Tab::Secrets]);
        assert_eq!(Tab::from_index(9), Tab::Text, "out of range → TEXT");
    }

    #[test]
    fn sections_filter_like_the_old_tabs() {
        let mut text = item(Kind::Text(Arc::from("Hello World")), false);
        text.id = 1;
        let mut files = item(Kind::Files(vec![PathBuf::from("/x/report.pdf")]), true);
        files.id = 2;
        let src = ClipboardSource::new(Snapshot {
            items: vec![text, files],
            secrets: Vec::new(),
        });
        let ids = |rows: Vec<Row>| {
            rows.iter()
                .map(|r| match r {
                    Row::Item(i) => i.id,
                    _ => 0,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(src.rows(0, "")), [1]);
        assert_eq!(ids(src.rows(0, "WORLD")), [1]);
        assert_eq!(ids(src.rows(1, "report")), [2]);
        assert_eq!(ids(src.rows(2, "")), [2]);
        assert!(src.rows(3, "").is_empty());
        assert_eq!(src.activate(&src.rows(0, "")[0]), Action::Paste);
    }
}
