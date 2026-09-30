//! The three views: each a list (left) and a detail (right) over the
//! shared [`Base`], behind the [`View`] trait the tab dispatches to.

pub mod dynamo;
pub mod s3;
pub mod valkey;

use kludge_tab_api::Form;

use crate::jobs::{Job, Outcome, ViewId};
use crate::window::{Detail, Pane};

/// Which pane has the keys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Focus {
    #[default]
    List,
    Detail,
}

/// What every view has.
#[derive(Debug, Default)]
pub struct Base {
    pub pane: Pane,
    pub detail: Option<Detail>,
    pub focus: Focus,
    /// The first listing was asked for (the tab asks once per profile).
    pub loaded: bool,
    /// Jobs in flight.
    pub loading: usize,
}

/// What a form's submit means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormKind {
    /// `file`, `key`: upload a local file.
    S3Put { bucket: String },
    /// `item`: DynamoDB JSON.
    DdbPut { table: String },
}

/// What a view asks the tab to do after a key.
pub enum Act {
    None,
    Run(Job),
    Copy(String),
    Note(String),
    /// A write: the tab checks `[cloud] allow_writes` first.
    Confirm {
        msg: String,
        job: Job,
    },
    Form {
        kind: FormKind,
        form: Form,
    },
}

/// One view's behaviour.
pub trait View {
    fn id(&self) -> ViewId;
    fn base(&self) -> &Base;
    fn base_mut(&mut self) -> &mut Base;
    /// The first listing.
    fn initial(&mut self) -> Job;
    /// `Enter` / `l` on the list.
    fn open(&mut self) -> Act;
    /// `h` on the list: up a level (`Act::None` at the top).
    fn back(&mut self) -> Act;
    /// `R`.
    fn refresh(&mut self) -> Act;
    /// `m`: the next page, when there is one.
    fn more(&mut self) -> Act;
    /// `y` on the list.
    fn copy_row(&self) -> Option<String>;
    /// `D`.
    fn delete(&self) -> Act;
    /// `P`.
    fn put(&self) -> Act;
    /// `/` submitted. Default: the list's local filter.
    fn apply_filter(&mut self, f: &str) -> Act {
        self.base_mut().pane.set_filter(f);
        Act::None
    }
    /// What `/` starts from.
    fn filter_value(&self) -> String {
        self.base().pane.filter.clone()
    }
    /// A finished job for this view.
    fn merge(&mut self, o: Outcome);
    /// The list's border title.
    fn list_title(&self) -> String;
    /// A one-line summary for the chat context (names, never values).
    fn summary(&self) -> String;
}

/// A fresh [`Base`] with rows `rows`, the cursor at the top.
pub(crate) fn listed(base: &mut Base, rows: Vec<String>) {
    base.pane.set_rows(rows, false);
    base.loaded = true;
}
