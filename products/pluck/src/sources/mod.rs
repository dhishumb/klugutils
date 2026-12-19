//! Sources: the lists the panel can show (decision 1 of the launcher
//! plan). A source gives rows for a query and says what picking a row
//! does; the panel (`app.rs`) owns search, keys, placement and painting.
//!
//! The clipboard (four sections), notes (3.5.0, flat, from `notes.rs`),
//! running processes (flat, refreshed while open), Tatami's windows (3.5.0,
//! macOS, only when the `tatami` CLI is found), containers (3.6.0, macOS,
//! only when `podman` or `docker` is found), Kludge (3.7.0, a tree: nested
//! levels loaded from Kludge's CLI, only when `kludge` is found), HTTP
//! (3.18.0, Kludge's HTTP verbs as their own entry, the same tree over
//! the same CLI: `http/`), Issei
//! (3.12.0, a tree over Issei's CLI, only when `issei` is found),
//! Artifactory (3.15.0, a tree over Artifactory's REST API through
//! `/usr/bin/curl`, macOS), Browser (3.22.0, Ermine through `ermine-cli`,
//! always present: without Ermine it searches in the default browser;
//! 3.28.0 its pull requests through `gh`, `github.rs`), Repos (3.29.0, a
//! GitHub repository browsed and grabbed through `gh` without a clone,
//! `repos.rs`, always present), Passwords (3.35.0, Yoink's logins through
//! the `yoink` CLI, only when it is found, `passwords.rs`) and
//! a transient `pluck menu` (flat, lines from stdin, present only while
//! one is pending). Since 3.22.0 the root is `root.rs`'s table: three
//! entries and four groups (3.35.0: four entries, Passwords after Notes), named by what they do, not by the product
//! behind them; `Registry` order is what root search walks.
//!
//! `cli.rs` and `env.rs` (3.12.0) are what the two tool sources share:
//! running a tool and logging its calls, and a level of keys edited in
//! the panel's search field (`env::KeyEditor`).
//!
//! A tree source (decision 1 of the Kludge plan) answers `rows_at(path, …)`
//! for a path of child indices from its top; the panel keeps the path, the
//! selection of each level and the breadcrumb. Flat sources are trees of
//! depth one: the default `rows_at` is `rows` at the top and nothing below.
//!
//! 3.32.0 (plan `docs/plans/pluck-big-lists.md`): "i think we should so
//! lazy laods if possible and use search to effectively show data" (the
//! user). A level whose rows can be kept says so (`rows_gen`: a number
//! that changes whenever its rows would), and the panel builds them once
//! per change rather than on every call; a level with more than the
//! panel's `BIG_LEVEL` entries to search (`search_size`) hands typed text
//! to a worker thread (`filter_job`).

pub mod apps;
pub mod artifactory;
pub mod browser;
pub mod cli;
pub mod clipboard;
pub mod containers;
pub mod env;
pub mod folders;
pub mod github;
pub mod http;
pub mod issei;
pub mod keys;
pub mod kludge;
pub mod menu;
pub mod notes;
pub mod passwords;
pub mod processes;
pub mod repos;
pub mod root;
pub mod sweep;
pub mod tatami;

use std::sync::atomic::AtomicBool;

use crate::app::Row;

/// A big level's filter on a worker thread (3.32.0, `Source::filter_job`):
/// the rows `rows_at` gives for the typed text. Once `stop` is set (a
/// newer text) it may end early: its rows are then not used.
pub type FilterJob = Box<dyn FnOnce(&AtomicBool) -> Vec<Row> + Send>;

pub use apps::AppsSource;
pub use artifactory::ArtifactorySource;
pub use browser::BrowserSource;
pub use clipboard::ClipboardSource;
pub use containers::{ContainerOp, ContainersSource};
pub use folders::FoldersSource;
pub use http::HttpSource;
pub use issei::IsseiSource;
pub use keys::KeysSource;
pub use kludge::KludgeSource;
pub use menu::MenuSource;
pub use notes::NotesSource;
pub use passwords::PasswordsSource;
pub use processes::ProcessSource;
pub use repos::ReposSource;
pub use tatami::{TatamiSource, TatamiThen};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SourceId {
    Clipboard,
    Notes,
    Passwords,
    Processes,
    Tatami,
    Containers,
    Kludge,
    Http,
    Issei,
    Artifactory,
    Browser,
    Repos,
    /// The folders of your terminal tabs and their git (Unreleased).
    Folders,
    /// Desktop apps (3.38.0, Linux).
    Apps,
    /// Every installed product's keys (3.51.0).
    Keys,
    Menu,
}

impl SourceId {
    /// The word the log uses (`panel shown (clipboard, 8 rows)`).
    pub fn log_name(self) -> &'static str {
        match self {
            SourceId::Clipboard => "clipboard",
            SourceId::Notes => "notes",
            SourceId::Passwords => "passwords",
            SourceId::Processes => "processes",
            SourceId::Tatami => "tatami",
            SourceId::Containers => "containers",
            SourceId::Kludge => "kludge",
            SourceId::Http => "http",
            SourceId::Issei => "issei",
            SourceId::Artifactory => "artifactory",
            SourceId::Browser => "browser",
            SourceId::Repos => "repos",
            SourceId::Folders => "folders",
            SourceId::Apps => "apps",
            SourceId::Keys => "keys",
            SourceId::Menu => "menu",
        }
    }
}

/// What picking a row does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Paste (or copy) the clipboard row: the panel's original behaviour.
    Paste,
    /// Answer the pending `pluck menu` with this line.
    Pick(String),
    /// Open this source (a root row: the pending menu).
    Drill(SourceId),
    /// Open an entry or a group of the main menu (3.22.0).
    Menu(root::Node),
    /// Open the jump key `root::JUMPS[n]` (3.35.0).
    Jump(usize),
    /// Copy these keys (3.51.0, a Keys row) and stay open.
    CopyKeys(String),
    /// Send SIGTERM (or SIGKILL with `force`) and stay open.
    Signal {
        pid: u32,
        force: bool,
    },
    /// Open the note editor on this note.
    OpenNote(u64),
    /// Hide, then `tatami focus --window-id <handle>` and the follow-up.
    Tatami {
        handle: u64,
        then: TatamiThen,
    },
    /// A container's shell, logs, stop or start, or ssh into the Podman
    /// machine.
    Container(ContainerOp),
    /// Open child `n` of the current level (a tree source's group row).
    Descend(usize),
    /// The same with the search kept as typed (3.27.0: Browser's `N more
    /// in Bookmarks` opens Bookmarks searched for it).
    DescendSearching(usize),
    /// Show the detail view of this row (`id` names it to its source).
    Detail(u64),
    /// Something only Kludge does: a run, a profile, a Ply session.
    Kludge(kludge::Op),
    /// The same for the HTTP entry (3.18.0: Kludge's tree, its own menu).
    Http(kludge::Op),
    /// Something only Issei does: a launch, a key's edit, a Ply session.
    Issei(issei::Op),
    /// Something only Artifactory does: the login's edit, a refresh.
    Artifactory(artifactory::Op),
    /// Something only the Browser does (3.22.0): a search, a tab, a pane.
    Browser(browser::Op),
    /// Open Repos (3.29.0) at what the field holds (a GitHub link).
    Repos(repos::Op),
    /// Something only Folders does (Unreleased): git in a folder of a
    /// terminal tab, its pane, its pull request.
    Folders(folders::Op),
    /// Something only Passwords does (3.35.0): copy a password, a
    /// username, open a site, generate one, unlock the vault.
    Passwords(passwords::Op),
    /// Start the app of Apps' row `id` (3.38.0, Linux) and hide.
    App(u64),
    /// Stay open and rebuild the rows. Nothing returns it in phase one; a
    /// phase-two `Run` item with `keep_open` will.
    #[allow(dead_code)]
    Refresh,
    Nothing,
}

/// Asks the panel for a frame from a worker thread (a level finished
/// loading).
pub type Waker = std::sync::Arc<dyn Fn() + Send + Sync>;

/// What a detail view shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Detail {
    /// Drawn in the header.
    pub title: String,
    pub body: Body,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Body {
    Loading,
    /// `truncated`: the output went past the cap (a dim `… truncated` line).
    Text {
        text: String,
        truncated: bool,
    },
    Failed(String),
    /// Text in pieces (3.8.0): dim ones (a run's stderr) and secret ones,
    /// drawn masked until `Ctrl+e` reveals them. `run`: a run view's
    /// state line.
    Rich {
        spans: Vec<Span>,
        truncated: bool,
        run: Option<RunState>,
    },
}

/// A detail that is code (3.20.0, a code hit's `kg show`): drawn a line
/// at a time with a line-number gutter, coloured by `file`'s extension,
/// browsed like JSON (`app/jsonui.rs`). The body's first `lines` lines
/// are the code; what follows (Kludge's notes) is drawn plain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeView {
    /// The file, absolute: what Open in Kludge opens.
    pub file: String,
    /// `repo/path`: what `Ctrl+p` copies, with the line.
    pub label: String,
    /// The number of the body's first line.
    pub first: u32,
    /// How many of the body's lines are code.
    pub lines: usize,
    /// The line the hit names (its declaration): lit, and gone to.
    pub hit: u32,
    /// What `Ctrl+p` copies instead of `label:line` (3.29.0: a Repos
    /// file's raw link). None: `label:line`.
    pub link: Option<String>,
}

/// A piece of a `Body::Rich`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub dim: bool,
    /// Masked (`mask`) unless the view is revealed.
    pub secret: bool,
    /// A JSON body's colour (3.18.0, `http::json`); `Tone::Text` is the
    /// text colour (or dim).
    pub tone: Tone,
}

/// What a piece of a formatted JSON body is, for its muted colour; since
/// 3.20.0 also a piece of code (`kludge::code`) or of a code hit's row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tone {
    #[default]
    Text,
    Key,
    Str,
    Num,
    /// `true`, `false`, `null`.
    Lit,
    /// `{ } [ ] , :`
    Punct,
    /// A keyword (3.20.0).
    Kw,
    /// A comment (3.20.0).
    Comment,
    /// A type, or a capitalised name (3.20.0).
    Type,
    /// Fainter than dim: a hit's score (3.20.0).
    Faint,
}

impl Span {
    pub fn plain(t: impl Into<String>) -> Span {
        Span {
            text: t.into(),
            dim: false,
            secret: false,
            tone: Tone::Text,
        }
    }
    pub fn dim(t: impl Into<String>) -> Span {
        Span {
            text: t.into(),
            dim: true,
            secret: false,
            tone: Tone::Text,
        }
    }
    pub fn secret(t: impl Into<String>) -> Span {
        Span {
            text: t.into(),
            dim: false,
            secret: true,
            tone: Tone::Text,
        }
    }
    pub fn toned(t: impl Into<String>, tone: Tone) -> Span {
        Span {
            text: t.into(),
            dim: false,
            secret: false,
            tone,
        }
    }
}

/// A text shown read-only (3.21.0, `Ctrl+o` on a clipboard item or a
/// note): JSON formatted as a send's body is (`http::json_text`), any
/// other text as it is. Display only: `Ctrl+c` copies the text as it is
/// stored, and nothing about the item or the note changes.
#[derive(Clone, Debug)]
pub struct TextView {
    pub id: u64,
    pub title: String,
    pub text: String,
    pub json: Option<http::Formatted>,
}

impl TextView {
    pub fn new(id: u64, title: String, text: &str) -> TextView {
        TextView {
            id,
            title,
            text: text.to_string(),
            json: http::json_text(text, false),
        }
    }

    pub fn detail(&self) -> Detail {
        let body = match &self.json {
            Some(f) => Body::Rich {
                spans: f.spans.clone(),
                truncated: f.truncated,
                run: None,
            },
            None => {
                let mut end = self.text.len().min(cli::CAP);
                while !self.text.is_char_boundary(end) {
                    end -= 1;
                }
                Body::Text {
                    text: self.text[..end].to_string(),
                    truncated: end < self.text.len(),
                }
            }
        };
        Detail {
            title: self.title.clone(),
            body,
        }
    }

    /// `Ctrl+c` (`pretty`: `Ctrl+j`): the footer line.
    pub fn copy(&self, pretty: bool) -> String {
        match &self.json {
            Some(f) => http::copy_body(f, pretty),
            None if pretty => "not JSON: nothing to pretty-print".into(),
            None => match crate::paste::copy_text(&self.text, true) {
                Ok(()) => "copied".into(),
                Err(e) => e,
            },
        }
    }
}

/// Whether `t` may be JSON (3.21.0): its first character opens an object,
/// an array or a string, a cheap look for the footer (`Ctrl+o` view).
pub fn looks_json(t: &str) -> bool {
    let t = t.trim_start();
    t.starts_with(['{', '[']) || t.starts_with("\"{") || t.starts_with("\"[")
}

/// A run view's state: a spinner and the time so far, then the end line
/// (`exit 0 · 1.2 s`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunState {
    Running { since: std::time::Instant },
    Done(String),
}

/// What a secret looks like until revealed: eight dots and its last four
/// characters, or only the dots when it is shorter than 12.
pub fn mask(s: &str) -> String {
    const DOTS: &str = "••••••••";
    let n = s.chars().count();
    if n < 12 {
        DOTS.to_string()
    } else {
        let tail: String = s.chars().skip(n - 4).collect();
        format!("{DOTS}{tail}")
    }
}

impl Body {
    /// The real text (secrets as they are), and whether any part is
    /// secret: what `Ctrl+c` copies, and whether history may keep it.
    pub fn copy_text(&self) -> Option<(String, bool)> {
        match self {
            Body::Text { text, .. } | Body::Failed(text) => Some((text.clone(), false)),
            Body::Rich { spans, .. } => Some((
                spans.iter().map(|s| s.text.as_str()).collect(),
                spans.iter().any(|s| s.secret),
            )),
            Body::Loading => None,
        }
    }

    /// Whether it holds a secret span (the footer offers `Ctrl+e`).
    pub fn has_secret(&self) -> bool {
        matches!(self, Body::Rich { spans, .. } if spans.iter().any(|s| s.secret))
    }
}

pub trait Source {
    fn id(&self) -> SourceId;
    fn name(&self) -> &str;
    /// Section names for the tab strip; empty for a flat source.
    fn sections(&self) -> &[&str];
    /// The rows of `section` matching `query` (already trimmed; matching
    /// is case-insensitive).
    fn rows(&self, section: usize, query: &str) -> Vec<Row>;
    fn activate(&self, row: &Row) -> Action;
    /// The search field's hint inside this source.
    fn hint(&self) -> String {
        format!("Search {}", self.name())
    }

    // ── tree sources (3.7.0); a flat source keeps the defaults ──

    /// Whether this source has levels (the panel then keeps a path).
    fn is_tree(&self) -> bool {
        false
    }
    /// The rows at `path` (child indices from the top) for `query`.
    fn rows_at(&self, path: &[usize], section: usize, query: &str) -> Vec<Row> {
        if path.is_empty() {
            self.rows(section, query)
        } else {
            Vec::new()
        }
    }
    /// The breadcrumb: this source's label, then the groups along `path`.
    fn crumbs(&self, _path: &[usize]) -> Vec<String> {
        vec![self.name().to_string()]
    }
    /// 3.32.0: a number that changes whenever `rows_at(path, section, q)`
    /// would give other rows for the same `q` (data loaded, a mark, a
    /// reload). None: not kept, so the panel builds the rows on each call.
    fn rows_gen(&self, _path: &[usize], _section: usize) -> Option<u64> {
        None
    }
    /// 3.32.0: how many entries typed text at `path` is matched against
    /// (0: few, or not counted). Over the panel's `BIG_LEVEL`, the filter
    /// runs on a worker (`filter_job`).
    fn search_size(&self, _path: &[usize], _section: usize) -> usize {
        0
    }
    /// 3.32.0: `rows_at(path, section, query)` as a job for a worker
    /// thread (a big level). None: the panel builds them on the frame.
    fn filter_job(&self, _path: &[usize], _section: usize, _query: &str) -> Option<FilterJob> {
        None
    }
    /// 3.32.0: a word for the footer while the level is still being
    /// filled in (Repos' `indexing paths…`).
    fn busy_note(&self, _path: &[usize], _query: &str) -> Option<String> {
        None
    }
    /// What typing does at `path` when it is more than a filter, said in
    /// the search field's hint after the breadcrumb (3.31.1: an S3
    /// folder's wildcard).
    fn search_tip(&self, _path: &[usize]) -> Option<&'static str> {
        None
    }
    /// The detail view of row `id` (after `Action::Detail`).
    fn detail(&self, _id: u64) -> Option<Detail> {
        None
    }
    /// The source was opened (a tree drops what it loaded long ago).
    fn on_open(&mut self) {}
    /// Each frame while the source shows `path`: take in finished work,
    /// start loading what the level needs, run a query level's command.
    fn visit(&mut self, _path: &[usize], _query: &str, _wake: &Waker) {}
    /// Each frame while the root shows (its search lists our rows).
    fn visit_root(&mut self, _query: &str, _wake: &Waker) {}
    /// `Ctrl+r` at `path`: load the level again.
    fn reload(&mut self, _path: &[usize]) {}
    /// Start whatever the detail view of `id` needs.
    fn open_detail(&mut self, _id: u64, _wake: &Waker) {}
    /// The detail view of `id` closed (or the panel hid): drop what it
    /// held (a token, a revealed request, a secret's value).
    fn close_detail(&mut self, _id: u64) {}
    /// The panel hid (3.9.0): drop what was shown revealed outside a
    /// detail view (Kludge's profile values) and any edit under way.
    fn on_hide(&mut self) {}
    /// The panel was tucked away (3.22.1, `Ctrl+Shift+h`): only what is
    /// shown revealed is masked again; an edit, a run, a level stay.
    fn on_tuck(&mut self) {}
    /// A run or a go-to handed to Ply's window landed there since the
    /// last ask (3.22.1): the panel hides, as losing the focus to Ply
    /// used to make it. Taken once; set when the source takes in its
    /// workers' results (a visit, `take_status`), never by this call.
    fn take_handoff(&mut self) -> bool {
        false
    }
    /// `Ctrl+e` in the detail of `id` (`on`: revealed). Masked spans need
    /// nothing from the source; a view Kludge masks itself (`http show`)
    /// is fetched again revealed.
    fn reveal(&mut self, _id: u64, _on: bool, _wake: &Waker) {}
    /// `Ctrl+c` in the detail of `id` when the source copies something
    /// other than the text shown: Some(footer line). None: the panel
    /// copies the body's real text.
    fn copy_detail(&mut self, _id: u64, _wake: &Waker) -> Option<String> {
        None
    }
    /// `Ctrl+j` in the detail of `id` (3.18.0): copy its body
    /// pretty-printed (a JSON response's). Some(footer line); None: the
    /// detail has no such thing.
    fn copy_pretty(&mut self, _id: u64) -> Option<String> {
        None
    }
    /// Whether `Ctrl+e` means something in the detail of `id` beyond its
    /// secret spans (a view the source masks itself).
    fn can_reveal(&self, _id: u64) -> bool {
        false
    }
    /// Whether the detail of `id` is code (3.20.0), and where it is from.
    /// None until its body is here.
    fn code_view(&self, _id: u64) -> Option<CodeView> {
        None
    }
    /// A row drawn in colours (3.20.0, a code hit's): the pieces of its
    /// text and of its hint, the hint in about `room` characters (3.21.0:
    /// a hit's path shortened to fit). None: drawn as text and a dim hint.
    fn row_spans(
        &self,
        _id: u64,
        _text: &str,
        _hint: &str,
        _room: usize,
    ) -> Option<(Vec<Span>, Vec<Span>)> {
        None
    }
    /// Keys the detail of `id` adds to the footer (after `Ctrl+c copy`).
    fn detail_keys(&self, _id: u64) -> Vec<String> {
        Vec::new()
    }
    /// A line for the footer from finished work (`copied`, an error).
    fn take_status(&mut self) -> Option<String> {
        None
    }
    /// The row to highlight in the level at `path` once it loaded (a
    /// picker's remembered place), taken once.
    fn take_preselect(&mut self, _path: &[usize]) -> Option<usize> {
        None
    }
    /// Open at `start` (3.22.0: Kludge's nodes, one entry each on the main
    /// menu). False: this source has no such place.
    fn enter_at(&mut self, _start: root::Start) -> bool {
        false
    }

    // ── what is kept, and for how long (Unreleased, `sweep`) ──

    /// The hourly sweep (`sweep::EVERY`), also while the panel is hidden:
    /// drop what was not used for `sweep::UNUSED` at `now`, cap finished
    /// runs, free nodes nothing reaches. Never what `held` names, a run
    /// still running or the user's content.
    fn sweep(&mut self, _now: std::time::Instant, _held: &sweep::InUse) {}
    /// Free the nodes nothing reaches (when the source opens, past
    /// `sweep::COMPACT_SLACK`); `held` as for `sweep`.
    fn compact(&mut self, _held: &sweep::InUse) {}
    /// The panel has been hidden for `sweep::VALUES_HOLD`: values a
    /// listing showed (a profile's, a project's env) go, and their
    /// levels list again when next shown.
    fn forget_values(&mut self) {}
}

/// A level whose rows can be code hits, shown in the preview pane under
/// the cursor (3.21.0: Kludge's `kg` hits; 3.40.0: Repos' code search).
/// Built from what the hit holds, never by a call per cursor move.
pub trait Hits {
    /// Whether row `id` is a hit (the pane shows while the list has one).
    fn is_hit(&self, id: u64) -> bool;
    /// Hit `id`'s preview.
    fn hit_preview(&self, id: u64) -> Option<kludge::code::Preview>;
    /// Whether its fuller lines are here (the pane is built again when
    /// they arrive).
    fn has_lines(&self, _id: u64) -> bool {
        false
    }
    /// Whether, at rest under the cursor, it is worth one call for its
    /// lines (`open_detail`).
    fn wants_lines(&self, _id: u64) -> bool {
        false
    }
    /// 3.44.0: hit `id`'s preview laid out for a pane `cols` characters
    /// wide (Browser's text results wrap their prose and size a table's
    /// columns to it); the code previews ignore the width.
    fn hit_preview_in(&self, id: u64, _cols: usize) -> Option<kludge::code::Preview> {
        self.hit_preview(id)
    }
    /// Whether the preview depends on the pane's width (it is built again
    /// when the width changes).
    fn by_width(&self) -> bool {
        false
    }
    /// A number that changes when what the hits show changes (the pane is
    /// built again); the code previews change only with `has_lines`.
    fn stamp(&self) -> u64 {
        0
    }
}

impl Hits for KludgeSource {
    fn is_hit(&self, id: u64) -> bool {
        KludgeSource::is_hit(self, id)
    }
    fn hit_preview(&self, id: u64) -> Option<kludge::code::Preview> {
        KludgeSource::hit_preview(self, id)
    }
    fn has_lines(&self, id: u64) -> bool {
        KludgeSource::has_lines(self, id)
    }
    fn wants_lines(&self, id: u64) -> bool {
        KludgeSource::wants_lines(self, id)
    }
}

/// The sources in root order: Clipboard, Notes, Passwords (when `yoink` was
/// found; 3.35.0), Processes, Tatami (when its
/// CLI was found), Containers (when Podman or Docker was found), Kludge,
/// HTTP (both when `kludge` was found) and Issei (when its CLI was found),
/// Artifactory (when curl was found), Browser (always; 3.22.0), Repos
/// (always; 3.29.0), Folders (when git was found; Unreleased), then Menu while one is pending. The root shows `root.rs`'s table, not this order.
/// The fields are typed because the panel drives a few
/// source-specific things (the clipboard's snapshot, the process refresh,
/// the menu's answer); everything else goes through `Source`.
pub struct Registry {
    pub clipboard: ClipboardSource,
    pub notes: NotesSource,
    pub passwords: Option<PasswordsSource>,
    pub processes: ProcessSource,
    pub tatami: Option<TatamiSource>,
    pub containers: Option<ContainersSource>,
    pub kludge: Option<KludgeSource>,
    pub http: Option<HttpSource>,
    pub issei: Option<IsseiSource>,
    pub artifactory: Option<ArtifactorySource>,
    pub browser: Option<BrowserSource>,
    pub repos: Option<ReposSource>,
    /// Unreleased: the folders of your Ply tabs (when git was found).
    pub folders: Option<FoldersSource>,
    pub apps: Option<AppsSource>,
    /// 3.51.0: every product's keys (always, in the daemon).
    pub keys: Option<KeysSource>,
    pub menu: Option<MenuSource>,
}

impl Registry {
    pub fn new() -> Registry {
        let mut r = Registry::with_tools(tatami::detect(), containers::detect());
        r.kludge = kludge::detect().map(KludgeSource::new);
        r.http = kludge::detect().map(http::new);
        r.issei = issei::detect().map(IsseiSource::new);
        r.artifactory = artifactory::detect().map(ArtifactorySource::new);
        r.browser = Some(BrowserSource::new(browser::detect()));
        r.repos = Some(ReposSource::new());
        r.folders = folders::detect().map(FoldersSource::new);
        r.passwords = passwords::detect().map(PasswordsSource::new);
        r.apps = apps::detect().then(AppsSource::new);
        r.keys = Some(KeysSource::new());
        r
    }

    /// The scenarios' registry (`src/scenarios`): every source `new`
    /// makes, each made as `new` makes it, its tool found only in `bin`
    /// (the scenario's scratch folder), never in an app bundle or the
    /// system's folders: no Browser engine (`/Applications/Ermine.app`
    /// is the user's), git the system's unless `bin` has one.
    #[cfg(test)]
    pub fn in_dir(bin: &std::path::Path) -> Registry {
        let tool = |name: &str| {
            let p = bin.join(name);
            crate::command::is_executable(&p).then_some(p)
        };
        let engines = containers::Engines {
            podman: tool("podman"),
            docker: tool("docker"),
        };
        let mut r = Registry::with_tools(tool("tatami"), engines);
        r.kludge = tool("kludge").map(KludgeSource::new);
        r.http = tool("kludge").map(http::new);
        r.issei = tool("issei").map(IsseiSource::new);
        r.artifactory = tool("curl").map(ArtifactorySource::new);
        r.browser = Some(BrowserSource::new(None));
        r.repos = Some(ReposSource::new());
        r.folders = tool("git").or_else(folders::detect).map(FoldersSource::new);
        r.passwords = tool("yoink").map(PasswordsSource::new);
        r.apps = apps::detect().then(AppsSource::new);
        r.keys = Some(KeysSource::new());
        r
    }

    /// The registry with the `tatami` CLI at `bin` (None: no Tatami source)
    /// and no Containers source.
    #[cfg(test)]
    pub fn with_tatami(bin: Option<std::path::PathBuf>) -> Registry {
        Registry::with_tools(bin, containers::Engines::default())
    }

    /// The registry with the `tatami` CLI at `tatami` and the container
    /// `engines` found (neither: no Containers source).
    pub fn with_tools(
        tatami: Option<std::path::PathBuf>,
        engines: containers::Engines,
    ) -> Registry {
        Registry {
            clipboard: ClipboardSource::default(),
            notes: NotesSource::default(),
            passwords: None,
            processes: ProcessSource::new(),
            tatami: tatami.map(TatamiSource::new),
            containers: engines.any().then(|| ContainersSource::new(engines)),
            kludge: None,
            http: None,
            issei: None,
            artifactory: None,
            browser: None,
            repos: None,
            folders: None,
            apps: None,
            keys: None,
            menu: None,
        }
    }

    /// Every source, in root order.
    pub fn sources(&self) -> Vec<&dyn Source> {
        let mut v: Vec<&dyn Source> = vec![&self.clipboard, &self.notes];
        if let Some(p) = &self.passwords {
            v.push(p);
        }
        v.push(&self.processes);
        if let Some(t) = &self.tatami {
            v.push(t);
        }
        if let Some(c) = &self.containers {
            v.push(c);
        }
        if let Some(k) = &self.kludge {
            v.push(k);
        }
        if let Some(h) = &self.http {
            v.push(h);
        }
        if let Some(i) = &self.issei {
            v.push(i);
        }
        if let Some(a) = &self.artifactory {
            v.push(a);
        }
        if let Some(b) = &self.browser {
            v.push(b);
        }
        if let Some(r) = &self.repos {
            v.push(r);
        }
        if let Some(f) = &self.folders {
            v.push(f);
        }
        if let Some(a) = &self.apps {
            v.push(a);
        }
        if let Some(k) = &self.keys {
            v.push(k);
        }
        if let Some(m) = &self.menu {
            v.push(m);
        }
        v
    }

    pub fn get(&self, id: SourceId) -> Option<&dyn Source> {
        self.sources().into_iter().find(|s| s.id() == id)
    }

    pub fn get_mut(&mut self, id: SourceId) -> Option<&mut dyn Source> {
        match id {
            SourceId::Clipboard => Some(&mut self.clipboard),
            SourceId::Notes => Some(&mut self.notes),
            SourceId::Passwords => self.passwords.as_mut().map(|s| s as &mut dyn Source),
            SourceId::Processes => Some(&mut self.processes),
            SourceId::Tatami => self.tatami.as_mut().map(|s| s as &mut dyn Source),
            SourceId::Containers => self.containers.as_mut().map(|s| s as &mut dyn Source),
            SourceId::Kludge => self.kludge.as_mut().map(|s| s as &mut dyn Source),
            SourceId::Http => self.http.as_mut().map(|s| s as &mut dyn Source),
            SourceId::Issei => self.issei.as_mut().map(|s| s as &mut dyn Source),
            SourceId::Artifactory => self.artifactory.as_mut().map(|s| s as &mut dyn Source),
            SourceId::Browser => self.browser.as_mut().map(|s| s as &mut dyn Source),
            SourceId::Repos => self.repos.as_mut().map(|s| s as &mut dyn Source),
            SourceId::Folders => self.folders.as_mut().map(|s| s as &mut dyn Source),
            SourceId::Apps => self.apps.as_mut().map(|s| s as &mut dyn Source),
            SourceId::Keys => self.keys.as_mut().map(|s| s as &mut dyn Source),
            SourceId::Menu => self.menu.as_mut().map(|s| s as &mut dyn Source),
        }
    }

    /// The source whose code hits the preview pane shows (3.40.0): Kludge's
    /// and HTTP's `kg` hits, Repos' code search.
    pub fn hits_of(&self, id: SourceId) -> Option<&dyn Hits> {
        match id {
            SourceId::Kludge | SourceId::Http => self.kludge_of(id).map(|k| k as &dyn Hits),
            SourceId::Repos => self.repos.as_ref().map(|r| r as &dyn Hits),
            // 3.44.0: a Google search's text results.
            SourceId::Browser => self.browser.as_ref().map(|b| b as &dyn Hits),
            // Unreleased: a changed file's diff.
            SourceId::Folders => self.folders.as_ref().map(|f| f as &dyn Hits),
            _ => None,
        }
    }

    /// The Kludge tree behind `id`: Kludge's own menu, or HTTP's (3.18.0).
    pub fn kludge_of(&self, id: SourceId) -> Option<&KludgeSource> {
        match id {
            SourceId::Kludge => self.kludge.as_ref(),
            SourceId::Http => self.http.as_ref(),
            _ => None,
        }
    }

    pub fn kludge_of_mut(&mut self, id: SourceId) -> Option<&mut KludgeSource> {
        match id {
            SourceId::Kludge => self.kludge.as_mut(),
            SourceId::Http => self.http.as_mut(),
            _ => None,
        }
    }

    /// The source's key editor, when it has levels of keys (Kludge's
    /// profiles, Issei's env) or a login (Artifactory's).
    pub fn editor(&self, id: SourceId) -> Option<&dyn env::KeyEditor> {
        match id {
            SourceId::Kludge => self.kludge.as_ref().map(|s| s as &dyn env::KeyEditor),
            SourceId::Http => self.http.as_ref().map(|s| s as &dyn env::KeyEditor),
            SourceId::Issei => self.issei.as_ref().map(|s| s as &dyn env::KeyEditor),
            SourceId::Artifactory => self.artifactory.as_ref().map(|s| s as &dyn env::KeyEditor),
            _ => None,
        }
    }

    pub fn editor_mut(&mut self, id: SourceId) -> Option<&mut dyn env::KeyEditor> {
        match id {
            SourceId::Kludge => self.kludge.as_mut().map(|s| s as &mut dyn env::KeyEditor),
            SourceId::Http => self.http.as_mut().map(|s| s as &mut dyn env::KeyEditor),
            SourceId::Issei => self.issei.as_mut().map(|s| s as &mut dyn env::KeyEditor),
            SourceId::Artifactory => self
                .artifactory
                .as_mut()
                .map(|s| s as &mut dyn env::KeyEditor),
            _ => None,
        }
    }

    /// Every key editor (an edit ends on any view change).
    pub fn editors_mut(&mut self) -> Vec<&mut dyn env::KeyEditor> {
        let mut v: Vec<&mut dyn env::KeyEditor> = Vec::new();
        if let Some(k) = self.kludge.as_mut() {
            v.push(k);
        }
        if let Some(h) = self.http.as_mut() {
            v.push(h);
        }
        if let Some(i) = self.issei.as_mut() {
            v.push(i);
        }
        if let Some(a) = self.artifactory.as_mut() {
            v.push(a);
        }
        v
    }
}

/// Whether `id`'s tool was found (cached detection, no process): what the
/// native show path sizes the root and a group by.
pub fn detected(id: SourceId) -> bool {
    match id {
        SourceId::Clipboard
        | SourceId::Notes
        | SourceId::Processes
        | SourceId::Browser
        | SourceId::Keys
        | SourceId::Repos => true,
        SourceId::Folders => folders::detect().is_some(),
        SourceId::Passwords => passwords::detect().is_some(),
        SourceId::Tatami => tatami::detect().is_some(),
        SourceId::Containers => containers::detect().any(),
        SourceId::Kludge | SourceId::Http => kludge::detect().is_some(),
        SourceId::Issei => issei::detect().is_some(),
        SourceId::Artifactory => artifactory::detect().is_some(),
        SourceId::Apps => apps::detect(),
        SourceId::Menu => menu::pending_len().is_some(),
    }
}

/// Rows the root lists when the panel opens on it (no query: its entries
/// and groups, 3.22.0), for the native show path. Safe from any thread.
pub fn root_len_on_show() -> usize {
    root::len_on_show(detected, menu::pending_len().is_some())
}

/// Case-insensitive substring match; `q` is lowercased already.
pub(crate) fn matches(text: &str, q: &str) -> bool {
    q.is_empty() || text.to_lowercase().contains(q)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                Row::Line { text, .. } => text.clone(),
                _ => panic!("menu rows are lines"),
            })
            .collect()
    }

    #[test]
    fn secrets_show_eight_dots_and_their_last_four() {
        assert_eq!(mask("short"), "••••••••");
        assert_eq!(mask("abcdefghijk"), "••••••••", "11 characters: all dots");
        assert_eq!(mask("abcdefghijkl"), "••••••••ijkl");
        assert_eq!(mask("ünïcödé-tökén-ÿz"), "••••••••n-ÿz");
        let b = Body::Rich {
            spans: vec![
                Span::plain("token  "),
                Span::secret("s3cr3t-value"),
                Span::dim("\n"),
            ],
            truncated: false,
            run: None,
        };
        assert_eq!(b.copy_text(), Some(("token  s3cr3t-value\n".into(), true)));
        assert!(b.has_secret());
    }

    #[test]
    fn menu_source_filters_and_picks() {
        let m = MenuSource::new(0, vec!["alpha".into(), "beta".into(), "gamma".into()], None);
        assert_eq!(m.id(), SourceId::Menu);
        assert!(m.sections().is_empty(), "a menu is flat");
        assert_eq!(texts(&m.rows(0, "")), ["alpha", "beta", "gamma"]);
        let hits = m.rows(0, "ET");
        assert_eq!(texts(&hits), ["beta"], "case-insensitive substring");
        assert_eq!(m.activate(&hits[0]), Action::Pick("beta".into()));
    }

    #[test]
    fn registry_order_is_clipboard_notes_processes_then_menu() {
        let mut r = Registry::with_tatami(None);
        let ids = |r: &Registry| r.sources().iter().map(|s| s.id()).collect::<Vec<_>>();
        assert_eq!(
            ids(&r),
            [SourceId::Clipboard, SourceId::Notes, SourceId::Processes]
        );
        r.menu = Some(MenuSource::new(1, vec!["x".into()], None));
        assert_eq!(
            ids(&r),
            [
                SourceId::Clipboard,
                SourceId::Notes,
                SourceId::Processes,
                SourceId::Menu
            ]
        );
        assert_eq!(r.get(SourceId::Menu).map(|s| s.name()), Some("Menu"));
    }
}

#[cfg(test)]
mod tatami_order {
    use super::*;

    #[test]
    fn tatami_sits_after_processes_and_before_the_menu() {
        let ids = |r: &Registry| r.sources().iter().map(|s| s.id()).collect::<Vec<_>>();
        let mut r = Registry::with_tatami(Some("/x/tatami".into()));
        r.menu = Some(MenuSource::new(1, vec!["x".into()], None));
        assert_eq!(
            ids(&r),
            [
                SourceId::Clipboard,
                SourceId::Notes,
                SourceId::Processes,
                SourceId::Tatami,
                SourceId::Menu
            ]
        );
        // A missing binary: no Tatami source at all.
        let r = Registry::with_tatami(None);
        assert!(r.get(SourceId::Tatami).is_none());
    }
}

#[cfg(test)]
mod containers_order {
    use super::*;
    use containers::Engines;

    #[test]
    fn containers_sit_after_tatami_and_before_the_menu() {
        let ids = |r: &Registry| r.sources().iter().map(|s| s.id()).collect::<Vec<_>>();
        let podman = Engines {
            podman: Some("/opt/homebrew/bin/podman".into()),
            docker: None,
        };
        let mut r = Registry::with_tools(Some("/x/tatami".into()), podman);
        r.menu = Some(MenuSource::new(1, vec!["x".into()], None));
        assert_eq!(
            ids(&r),
            [
                SourceId::Clipboard,
                SourceId::Notes,
                SourceId::Processes,
                SourceId::Tatami,
                SourceId::Containers,
                SourceId::Menu
            ]
        );
        let docker = Engines {
            podman: None,
            docker: Some("/usr/local/bin/docker".into()),
        };
        let r = Registry::with_tools(None, docker);
        assert_eq!(
            r.get(SourceId::Containers).map(|s| s.name()),
            Some("Containers"),
            "Docker alone is enough"
        );
        // Neither engine found: no Containers entry in the root.
        let r = Registry::with_tools(None, Engines::default());
        assert!(r.get(SourceId::Containers).is_none());
    }
}
