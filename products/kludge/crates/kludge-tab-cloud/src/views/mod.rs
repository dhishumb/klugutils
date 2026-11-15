//! The six views: each three panes over the shared [`Base`] - left
//! (the top-level list: Valkey connections + namespaces, S3 buckets,
//! DynamoDB tables, the Vault applications, the Lambda functions, the
//! Adapt sections),
//! middle (the drill-down: keys, prefixes and objects, items) and the
//! detail - behind the [`View`] trait the tab dispatches to. The tab
//! owns the keys that mean the same everywhere (moving, `/`, paging,
//! `[` / `]`); a view says what opening, going up, re-reading, copying,
//! exporting and writing mean for it.

pub mod adapt;
pub mod dynamo;
pub mod lambda;
pub mod s3;
pub mod valkey;
pub mod vault;

use kludge_tab_api::Form;

use crate::detail::Detail;
use crate::dynamo::TableDesc;
use crate::export::ExportForm;
use crate::jobs::{Job, Outcome, ViewId};
use crate::window::Pane;

/// Which pane has the keys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Focus {
    #[default]
    Left,
    Middle,
    Detail,
}

/// What every view has.
#[derive(Debug, Default)]
pub struct Base {
    pub left: Pane,
    pub mid: Pane,
    pub detail: Option<Detail>,
    pub focus: Focus,
    /// The first listing was asked for (the tab asks once per profile).
    pub loaded: bool,
    /// Jobs in flight.
    pub loading: usize,
    /// A middle-pane page is in flight (so "load more" asks once).
    pub paging: bool,
    /// `G`: keep loading pages until the end (`Esc` stops).
    pub load_all: bool,
    /// ... or until the middle pane holds this many rows.
    pub load_until: usize,
}

impl Base {
    /// The list pane `f` names (the detail has none).
    pub fn pane_mut(&mut self, f: Focus) -> Option<&mut Pane> {
        match f {
            Focus::Left => Some(&mut self.left),
            Focus::Middle => Some(&mut self.mid),
            Focus::Detail => None,
        }
    }

    /// [`Base::pane_mut`], shared.
    pub fn pane(&self, f: Focus) -> Option<&Pane> {
        match f {
            Focus::Left => Some(&self.left),
            Focus::Middle => Some(&self.mid),
            Focus::Detail => None,
        }
    }
}

/// What a form's submit means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormKind {
    /// `file`, `key`: upload a local file.
    S3Put { bucket: String },
    /// `item`: DynamoDB JSON.
    DdbPut { table: String },
    /// `Q`: the query form over the table's description (keys, indexes).
    DdbQuery { table: String, desc: Box<TableDesc> },
}

impl FormKind {
    /// Does submitting it write to the cloud (`[cloud] allow_writes`)?
    pub fn is_write(&self) -> bool {
        !matches!(self, FormKind::DdbQuery { .. })
    }
}

/// What a view asks the tab to do after a key.
pub enum Act {
    None,
    Run(Job),
    Copy(String),
    /// Copy `.0`; the status line says `copied <.1>`.
    CopyAs(String, String),
    Note(String),
    /// The status line's error.
    Error(String),
    /// A write: the tab checks `[cloud] allow_writes` first.
    Confirm {
        msg: String,
        job: Job,
    },
    Form {
        kind: FormKind,
        form: Form,
    },
    /// `s`: the export chooser.
    Export(ExportForm),
    /// `Enter` on a Valkey connection: connect this session to it.
    Connect(String),
    /// Bring view `v` to the front (Adapt, once `A`'s hash is known to
    /// be a provider's).
    Show(ViewId),
    /// Several, in order.
    Batch(Vec<Act>),
}

/// A list count: `1000 of ?` while there are more pages.
pub fn count(n: usize, more: bool) -> String {
    if more {
        format!("{n} of ?")
    } else {
        n.to_string()
    }
}

/// One view's behaviour.
pub trait View {
    fn id(&self) -> ViewId;
    fn base(&self) -> &Base;
    fn base_mut(&mut self) -> &mut Base;
    /// The first listing.
    fn initial(&mut self) -> Job;
    /// The first listing as an act (a view that starts with several
    /// reads at once returns a batch).
    fn initial_act(&mut self) -> Act {
        Act::Run(self.initial())
    }
    /// The three panes' widths in percent (left, middle, detail).
    fn widths(&self) -> [u16; 3] {
        [22, 33, 45]
    }
    /// The cursor of list `f` moved (`j` / `k` / `g` / `G` / a page).
    fn moved(&mut self, _f: Focus) -> Act {
        Act::None
    }
    /// `Enter` / `l` on the left list.
    fn open_left(&mut self) -> Act;
    /// `Enter` / `l` on the middle list.
    fn open_mid(&mut self) -> Act;
    /// `h` / `Backspace` on the middle list: up a level, or `None` at
    /// its top (the tab moves to the left pane).
    fn up_mid(&mut self) -> Option<Act>;
    /// `h` / `Left` on the left list (Valkey: collapse a namespace node).
    /// Returns whether it did anything.
    fn left_back(&mut self) -> bool {
        false
    }
    /// The `/` filter of list `f` changed (a keystroke, a paste, a clear).
    fn filter_changed(&mut self, _f: Focus) {}
    /// Work the front view wants now, asked from `poll` (the Valkey
    /// badges of the rows on screen, a settled cursor move's detail).
    fn wanted(&mut self) -> Vec<Job> {
        Vec::new()
    }
    /// Something is due soon without a job in flight (a debounced
    /// detail): `poll` reports activity meanwhile.
    fn busy(&self) -> bool {
        false
    }
    /// `R` on pane `f`.
    fn refresh(&mut self, f: Focus) -> Act;
    /// The middle pane's next page, when there is one.
    fn next_page(&self) -> Option<Job>;
    /// `y` on a list.
    fn copy_row(&self, f: Focus) -> Option<String>;
    /// `D`.
    fn delete(&self) -> Act;
    /// `P`.
    fn put(&self) -> Act;
    /// `Q`: a query form (DynamoDB); elsewhere a note.
    fn query(&mut self, _f: Focus) -> Act {
        Act::Note("Q queries a DynamoDB table (view 3)".into())
    }
    /// `Enter` in a list's `/` prompt (the filter already applied live).
    fn filter_done(&mut self, _f: Focus) -> Act {
        Act::None
    }
    /// `Esc` on a list with nothing typed: clear its filter.
    fn clear(&mut self, f: Focus) -> Act {
        if let Some(p) = self.base_mut().pane_mut(f)
            && !p.filter.is_empty()
        {
            p.set_filter("");
            return Act::Note("filter cleared".into());
        }
        Act::None
    }
    /// `s` on pane `f`.
    fn export(&self, f: Focus) -> Act;
    /// A finished job for this view; may ask for a follow-up.
    fn merge(&mut self, o: Outcome) -> Act;
    /// The left list's border title.
    fn left_title(&self) -> String;
    /// The middle list's border title.
    fn mid_title(&self) -> String;
    /// What an empty middle pane says.
    fn mid_hint(&self) -> &'static str;
    /// A one-line summary for the chat context (names, never values).
    fn summary(&self) -> String;
}
