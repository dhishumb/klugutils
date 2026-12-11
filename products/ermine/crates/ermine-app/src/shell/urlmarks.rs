//! Quickmarks and bookmarks in the shell: the files under `~/.ermine`, the
//! `bookmark-*` / `quickmark-*` commands, imports and the `ermine://bookmarks` actions.
//! The data structures, file formats and importers are `ermine_core::urlmarks`.

use super::*;
use ermine_core::bookmark_jump::{self, Kind, Picker, Step};
use ermine_core::completion::Item;
use ermine_core::hints::{HintMode, HintSettings};
use ermine_core::urlmarks::{self, Added, Bookmarks, Quickmarks};
use std::path::PathBuf;

pub struct Urlmarks {
    pub quickmarks: Quickmarks,
    pub bookmarks: Bookmarks,
    /// Why `bookmarks.toml` could not be read. While set, the file is never written, so a
    /// typo in a hand edit does not cost the user their bookmarks.
    pub broken: Option<String>,
    /// A secret for this run, embedded in the `ermine://bookmarks` action links: an
    /// action URL without it is refused (`Shell::page_action`).
    pub token: String,
}

fn quickmarks_path() -> PathBuf {
    crate::ermine_dir().join("quickmarks")
}

fn bookmarks_path() -> PathBuf {
    crate::ermine_dir().join("bookmarks.toml")
}

/// qutebrowser's format, read once when `bookmarks.toml` does not exist; never written.
fn legacy_bookmarks_path() -> PathBuf {
    crate::ermine_dir().join("bookmarks").join("urls")
}

/// The current time as RFC 3339 (`added` of new bookmarks).
pub fn now_rfc3339() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    urlmarks::rfc3339(secs)
}

/// 128 bits from the OS's random source (`getentropy`, else `/dev/urandom`) as hex, new
/// each run. Without either there is no safe token, so the browser does not start.
/// Also the fingerprinting key (`scripts.rs`).
pub(super) fn new_token() -> String {
    let mut buf = [0u8; 16];
    // SAFETY: `buf` is 16 writable bytes; getentropy takes up to 256.
    let ok = unsafe { libc::getentropy(buf.as_mut_ptr().cast(), buf.len()) } == 0
        || std::fs::File::open("/dev/urandom")
            .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut buf))
            .is_ok();
    assert!(ok, "no random source for the ermine:// page token");
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether `given` equals `token`, in time that depends only on the lengths (the token
/// is a secret; an empty one never matches).
fn token_matches(given: &str, token: &str) -> bool {
    let (a, b) = (given.as_bytes(), token.as_bytes());
    if a.len() != b.len() || b.is_empty() {
        return false;
    }
    let diff = a
        .iter()
        .zip(b)
        .fold(0u8, |acc, (x, y)| std::hint::black_box(acc | (x ^ y)));
    diff == 0
}

/// The gate in front of every page action: the request comes from a frame showing an
/// `ermine://`/`qute://` page and carries this run's token.
pub(super) fn action_permitted(initiator: &str, given: &str, token: &str) -> bool {
    let from_page = initiator.starts_with("ermine://") || initiator.starts_with("qute://");
    from_page && token_matches(given, token)
}

/// Whether a page action's command line is exactly one command, one in `allowed`, with no
/// `{variables}`. The links carry bookmark URLs and folder names, which may come from an
/// imported file or from a page's own URL: a `;;` in one must not start a second command.
fn one_page_command(
    cmd: &str,
    allowed: &[&str],
    registry: &ermine_core::command::CommandRegistry,
    config: &ermine_core::command::ParserConfig,
    mode: KeyMode,
) -> bool {
    let parsed = runner::run(cmd, None, registry, config, mode, |_| {
        Err("no variables in page actions".into())
    });
    match parsed.as_deref() {
        Ok([Ok(inv)]) if allowed == THEMES_ACTIONS => theme_command(inv),
        Ok([Ok(inv)]) => allowed.contains(&inv.name.as_str()),
        _ => false,
    }
}

/// `ermine://themes` may only run `set colors.theme NAME` with a theme's name: no flags,
/// no other setting.
fn theme_command(inv: &runner::Invocation) -> bool {
    inv.name == "set"
        && inv.count.is_none()
        && inv.args.pos(0) == Some("colors.theme")
        && inv
            .args
            .pos(1)
            .is_some_and(|n| ermine_core::themes::get(n).is_some())
        && inv.args.pos(2).is_none()
        && !["temp", "print"].iter().any(|f| inv.args.flag(f))
        && inv.args.value("pattern").is_none()
}

/// Where `:bookmark-import FORMAT` looks without a path: the first that exists.
fn default_import_paths(format: &str) -> Vec<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    match format {
        "chrome" => {
            let base = if cfg!(target_os = "macos") {
                let support = home.join("Library").join("Application Support");
                vec![
                    support.join("Google").join("Chrome"),
                    support.join("Chromium"),
                ]
            } else {
                vec![config.join("google-chrome"), config.join("chromium")]
            };
            base.into_iter()
                .map(|b| b.join("Default").join("Bookmarks"))
                .collect()
        }
        "qutebrowser" => vec![
            home.join(".qutebrowser").join("bookmarks").join("urls"),
            config.join("qutebrowser").join("bookmarks").join("urls"),
        ],
        _ => Vec::new(),
    }
}

/// `"Other bookmarks"` -> `Other bookmarks`: completion quotes arguments with spaces, and
/// commands with `maxsplit` keep the quotes.
fn unquote(s: &str) -> String {
    let s = s.trim();
    match s.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
        Some(inner) => inner.replace("\\\"", "\""),
        None => s.to_string(),
    }
}

/// A bookmark's title for a prompt or message: the URL when it has none, cut at 60
/// characters.
fn short_title(title: &str, url: &str) -> String {
    let t = if title.trim().is_empty() {
        url
    } else {
        title.trim()
    };
    match t.char_indices().nth(60) {
        Some((i, _)) => format!("{}…", &t[..i]),
        None => t.to_string(),
    }
}

/// `Work/Jira`, or `the top level` for the empty path.
pub fn folder_name(folder: &str) -> &str {
    if folder.is_empty() {
        "the top level"
    } else {
        folder
    }
}

/// The picker's statusbar hint: what the keys do in its state.
fn jump_hint(p: &Picker) -> String {
    if p.filter().is_some() {
        "a number opens, Enter the selected; Backspace edits, Escape closes".into()
    } else {
        "a label opens (with Shift in a new tab), / filters; Backspace goes up, Escape closes"
            .into()
    }
}

/// The picker's rows for the completion panel: label, title, host or count, under
/// Folders / Bookmarks / Quickmarks.
pub(super) fn jump_view(p: &Picker) -> ui::CompletionView {
    let mut categories: Vec<(String, Vec<[String; 3]>)> = Vec::new();
    let mut selected = None;
    for (i, r) in p.visible().into_iter().enumerate() {
        let name = match r.kind {
            Kind::Folder | Kind::Quickmarks => "Folders",
            Kind::Bookmark => "Bookmarks",
            Kind::Quickmark => "Quickmarks",
        };
        if categories.last().is_none_or(|(n, _)| n != name) {
            categories.push((name.to_string(), Vec::new()));
        }
        let ci = categories.len() - 1;
        let rows = &mut categories[ci].1;
        if i == p.selected() {
            selected = Some((ci, rows.len()));
        }
        rows.push([r.label.clone(), r.title.clone(), r.detail.clone()]);
    }
    if categories.is_empty() {
        categories.push(("No match".into(), Vec::new()));
    }
    let rows = categories.len() + categories.iter().map(|(_, r)| r.len()).sum::<usize>();
    ui::CompletionView {
        categories,
        selected,
        strip: Vec::new(),
        height: (rows as f32 * ui::COMPLETION_ROW_H).min(360.0),
    }
}

/// `%XX` for everything but unreserved characters (the action links' query values).
pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match bytes[i] {
            b'%' if hex.is_some() => {
                out.extend(hex);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Urlmarks {
    /// Read the files (missing files mean no marks). `quickmarks` has qutebrowser's format;
    /// bookmarks come from `bookmarks.toml`, or once from qutebrowser's `bookmarks/urls`.
    pub fn load() -> Self {
        let (bookmarks, broken) = Self::read_bookmarks();
        Self {
            quickmarks: Self::read_quickmarks(),
            bookmarks,
            broken,
            token: new_token(),
        }
    }

    fn read_quickmarks() -> Quickmarks {
        let text = std::fs::read_to_string(quickmarks_path()).unwrap_or_default();
        let (marks, errors) = Quickmarks::parse(&text);
        for e in errors {
            tracing::warn!("quickmarks: {e}");
        }
        marks
    }

    /// `bookmarks.toml`; without it, `bookmarks/urls` migrated to the top level (and
    /// written as `bookmarks.toml`; the old file is left alone).
    fn read_bookmarks() -> (Bookmarks, Option<String>) {
        let path = bookmarks_path();
        match std::fs::read_to_string(&path) {
            Ok(text) => match Bookmarks::from_toml(&text) {
                Ok((marks, warnings)) => {
                    for w in warnings {
                        tracing::warn!("{w}");
                    }
                    (marks, None)
                }
                Err(e) => {
                    let why = format!("{}: {e}", path.display());
                    tracing::error!("bookmarks not loaded, the file is left as it is: {why}");
                    (Bookmarks::default(), Some(why))
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let Ok(text) = std::fs::read_to_string(legacy_bookmarks_path()) else {
                    return (Bookmarks::default(), None);
                };
                let marks = Bookmarks::from_qutebrowser(&text, &now_rfc3339());
                tracing::info!(
                    "migrated {} bookmarks from bookmarks/urls to bookmarks.toml",
                    marks.len()
                );
                if !marks.is_empty() {
                    write_file(path, marks.to_toml());
                }
                (marks, None)
            }
            Err(e) => {
                let why = format!("{}: {e}", path.display());
                tracing::error!("bookmarks not loaded: {why}");
                (Bookmarks::default(), Some(why))
            }
        }
    }
}

/// Write `text` to `path` off the main thread (the files are tiny, but the main thread
/// never does file I/O), through a temporary file and a rename.
fn write_file(path: PathBuf, text: String) {
    std::thread::spawn(move || {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = path.with_extension("tmp");
        let result = std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, &path));
        if let Err(e) = result {
            tracing::error!("writing {}: {e}", path.display());
        }
    });
}

/// The commands `ermine://bookmarks` links may run.
const PAGE_ACTIONS: &[&str] = &[
    "bookmark-del",
    "bookmark-move",
    "bookmark-folder-del",
    "bookmark-folder-rename",
    "bookmark-key",
    "cmd-set-text",
];

/// The commands `ermine://tabs` links may run: focusing a tab or one of its panes.
const TABS_ACTIONS: &[&str] = &["tab-select"];

/// `ermine://themes`: `set`, and only as `theme_command` allows it.
const THEMES_ACTIONS: &[&str] = &["set"];

impl Shell {
    fn save_quickmarks(&self) {
        write_file(quickmarks_path(), self.urlmarks.quickmarks.to_text());
    }

    /// Write `bookmarks.toml` and reload the `ermine://bookmarks` pages. Returns false (and
    /// says why) when the file could not be read at startup and is protected.
    fn save_bookmarks(&mut self) -> bool {
        if self.bookmarks_locked() {
            return false;
        }
        write_file(bookmarks_path(), self.urlmarks.bookmarks.to_toml());
        self.reload_bookmark_pages();
        true
    }

    /// True (and says why) while `bookmarks.toml` could not be read: commands that change
    /// bookmarks check this first, so memory and file never part ways.
    fn bookmarks_locked(&mut self) -> bool {
        let Some(why) = &self.urlmarks.broken else {
            return false;
        };
        self.error(format!(
            "bookmarks.toml could not be read, so it is not overwritten ({why}); \
             fix it and run :bookmarks-reload"
        ));
        true
    }

    /// Every pane showing `ermine://bookmarks`, in every window, shows the change.
    fn reload_bookmark_pages(&self) {
        let is_page = |url: &str| {
            url.starts_with("ermine://bookmarks") || url.starts_with("qute://bookmarks")
        };
        let panes = self
            .tabs
            .iter()
            .chain(self.others.iter().flat_map(|w| w.tabs.iter()))
            .flat_map(|t| t.panes());
        for p in panes
            .filter(|p| is_page(&p.url))
            .filter_map(|p| p.browser.as_ref())
        {
            p.reload();
        }
    }

    /// The current page's URL without a password, as qutebrowser stores bookmarks.
    fn current_url_for_marks(&self) -> String {
        hints::strip_password(&self.state.url)
    }

    /// `open` semantics shared by `bookmark-load` / `quickmark-load`.
    fn open_mark(&mut self, url: &str, tab: bool, bg: bool, window: bool, name: &str) {
        if window {
            let _ = name;
            return self.open_window_here(url.to_string());
        }
        if tab || bg {
            let pos = self.new_tab_index(false);
            self.open_tab(url, bg, pos);
        } else {
            self.navigate(url);
        }
    }

    /// The existing folders as prompt suggestions (with their bookmark counts).
    fn folder_suggestions(&self) -> (String, Vec<Item>) {
        let b = &self.urlmarks.bookmarks;
        let items = b
            .folders()
            .iter()
            .map(|f| Item {
                text: f.clone(),
                desc: match b.count_in(f) {
                    1 => "1 bookmark".into(),
                    n => format!("{n} bookmarks"),
                },
                extra: String::new(),
            })
            .collect();
        ("Folders".into(), items)
    }

    /// Ask for a bookmark folder (`what` names the bookmark), the existing folders listed
    /// as completion; `done` gets the answer (`""` is the top level), Escape cancels.
    fn ask_folder(&mut self, what: String, done: impl FnOnce(&mut Shell, String) + Send + 'static) {
        let suggest = self.folder_suggestions();
        // The second line is the answer field's placeholder (`PromptView::hint`).
        let hint = if suggest.1.is_empty() {
            "no folders yet: type a name to create one (Work/Jira); Enter alone: top level"
        } else {
            "Tab picks a folder, a new name creates one; Enter alone: top level"
        };
        self.ask(Prompt {
            title: format!("{what}:\n{hint}"),
            kind: PromptKind::Text {
                default: String::new(),
                suggest: Some(suggest),
                on_answer: Box::new(move |s, answer| {
                    if let Some(folder) = answer {
                        done(s, folder);
                    }
                }),
            },
        });
    }

    /// Ask where to move the bookmark of `url` (`gM` on a bookmarked page, `:bookmark-move
    /// URL`, the bookmarks page's "move").
    fn ask_move(&mut self, url: String) {
        let Some(b) = self.urlmarks.bookmarks.get(&url) else {
            return self.error(format!("Bookmark '{url}' not found!"));
        };
        let what = format!(
            "Move \"{}\" from {} to folder",
            short_title(&b.title, &url),
            folder_name(&b.folder)
        );
        self.ask_folder(what, move |s, folder| s.bookmark_move(&url, &folder));
    }

    fn bookmark_move(&mut self, url: &str, folder: &str) {
        if self.bookmarks_locked() {
            return;
        }
        match self.urlmarks.bookmarks.move_to(url, folder) {
            Ok(new_folder) => {
                if !self.save_bookmarks() {
                    return;
                }
                let folder = urlmarks::normalize_folder(folder);
                let new = if new_folder { " (new folder)" } else { "" };
                let title = self.urlmarks.bookmarks.get(url).map_or("", |b| &b.title);
                self.info(format!(
                    "Moved \"{}\" to {}{new}",
                    short_title(title, url),
                    folder_name(&folder)
                ));
            }
            Err(e) => self.error(e.to_string()),
        }
    }

    /// Add a bookmark and say where it went.
    pub(super) fn bookmark_add(&mut self, url: &str, title: &str, folder: &str, toggle: bool) {
        if self.bookmarks_locked() {
            return;
        }
        let folder = urlmarks::normalize_folder(folder);
        match self
            .urlmarks
            .bookmarks
            .add(url, title, &folder, &now_rfc3339(), toggle)
        {
            Ok(Added::Added { new_folder }) => {
                if !self.save_bookmarks() {
                    return;
                }
                let place = match (folder.is_empty(), new_folder) {
                    (true, _) => match self.first_key("normal", "bookmark-add --ask-folder") {
                        Some(key) => format!(" at the top level; {key} files it into a folder"),
                        None => " at the top level".to_string(),
                    },
                    (false, false) => format!(" in {folder}"),
                    (false, true) => format!(" in {folder} (new folder)"),
                };
                self.info(format!("Bookmarked \"{}\"{place}", short_title(title, url)));
            }
            Ok(Added::Removed) => {
                if self.save_bookmarks() {
                    self.info(format!("Removed bookmark {url}"));
                }
            }
            Err(e) => self.error(e.to_string()),
        }
    }

    pub(super) fn cmd_urlmark(&mut self, inv: &Invocation) {
        let args = &inv.args;
        let changes_bookmarks = matches!(
            inv.name.as_str(),
            "bookmark-add"
                | "bookmark-del"
                | "bookmark-move"
                | "bookmark-folder-rename"
                | "bookmark-folder-del"
                | "bookmark-folder-new"
                | "bookmark-import"
                | "bookmark-key"
        ) || (inv.name == "bookmark-load" && args.flag("delete"));
        if changes_bookmarks && self.bookmarks_locked() {
            return;
        }
        match inv.name.as_str() {
            "bookmark-add" => {
                let (url, title) = match (args.pos(0), args.pos(1)) {
                    (Some(_), None) => {
                        return self
                            .error("Title must be provided if url has been provided".into());
                    }
                    (Some(u), Some(t)) => (self.fuzzy_url(u), t.to_string()),
                    (None, _) => (self.current_url_for_marks(), self.state.title.clone()),
                };
                if url.is_empty() {
                    return self.error("No URL to bookmark".into());
                }
                let toggle = args.flag("toggle");
                if args.flag("ask-folder") && args.value("folder").is_none() {
                    // `gM` on a page already bookmarked files that bookmark instead.
                    if self.urlmarks.bookmarks.contains(&url) && !toggle {
                        return self.ask_move(url);
                    }
                    let what = format!("Folder for \"{}\"", short_title(&title, &url));
                    return self.ask_folder(what, move |s, folder| {
                        s.bookmark_add(&url, &title, &folder, toggle);
                    });
                }
                let folder = args.value("folder").unwrap_or("").to_string();
                self.bookmark_add(&url, &title, &folder, toggle);
            }
            "bookmark-del" => {
                if args.flag("all") {
                    self.urlmarks.bookmarks.clear();
                    if self.save_bookmarks() {
                        self.info("All bookmarks deleted.".into());
                    }
                    return;
                }
                let url = match args.pos(0) {
                    Some(u) => u.to_string(),
                    None => self.current_url_for_marks(),
                };
                match self.urlmarks.bookmarks.delete(&url) {
                    Ok(()) => {
                        if self.save_bookmarks() {
                            self.info(format!("Removed bookmark {url}"));
                        }
                    }
                    Err(e) => self.error(e.to_string()),
                }
            }
            "bookmark-load" => {
                let Some(raw) = args.pos(0) else {
                    return self.error("bookmark-load: url is required".into());
                };
                let url = self.fuzzy_url(raw);
                self.open_mark(
                    &url,
                    args.flag("tab"),
                    args.flag("bg"),
                    args.flag("window"),
                    "bookmark-load",
                );
                if args.flag("delete") {
                    match self.urlmarks.bookmarks.delete(raw) {
                        Ok(()) => {
                            if self.save_bookmarks() {
                                self.info(format!("Removed bookmark {raw}"));
                            }
                        }
                        Err(e) => self.error(e.to_string()),
                    }
                }
            }
            "bookmark-list" => {
                let page = if args.flag("jump") {
                    "ermine://bookmarks#bookmarks".to_string()
                } else {
                    "ermine://bookmarks".to_string()
                };
                self.open_mark(
                    &page,
                    args.flag("tab"),
                    args.flag("bg"),
                    args.flag("window"),
                    "bookmark-list",
                );
            }
            "bookmark-jump" => {
                self.jump_open(args.flag("tab"), args.flag("bg"), args.flag("window"));
            }
            "bookmark-key" => {
                let url = match args.value("url") {
                    Some(u) => u.to_string(),
                    None => self.current_url_for_marks(),
                };
                let Some(b) = self.urlmarks.bookmarks.get(&url) else {
                    let add = self
                        .first_key("normal", "bookmark-add")
                        .unwrap_or_else(|| ":bookmark-add".into());
                    return self.error(format!("{url} is not bookmarked ({add} bookmarks it)"));
                };
                if let Some(key) = args.pos(0) {
                    return self.bookmark_set_key(&url, key);
                }
                let (title, current) = (short_title(&b.title, &url), b.key.clone());
                self.ask(Prompt {
                    title: format!(
                        "Key for \"{title}\" in {}:\nlowercase, up to {} characters; \
                         empty: a generated label",
                        folder_name(&b.folder),
                        urlmarks::MAX_KEY_LEN
                    ),
                    kind: PromptKind::Text {
                        default: current,
                        suggest: None,
                        on_answer: Box::new(move |s, answer| {
                            if let Some(key) = answer {
                                s.bookmark_set_key(&url, &key);
                            }
                        }),
                    },
                });
            }
            "bookmarks-reload" => {
                let (marks, broken) = Urlmarks::read_bookmarks();
                self.urlmarks.bookmarks = marks;
                self.urlmarks.broken = broken.clone();
                self.reload_bookmark_pages();
                match broken {
                    Some(why) => self.error(format!("Bookmarks not loaded: {why}")),
                    None => {
                        let n = self.urlmarks.bookmarks.len();
                        self.info(format!("Reloaded {n} bookmarks."));
                    }
                }
            }
            "bookmark-move" => {
                let Some(url) = args.pos(0) else {
                    return self.error("bookmark-move: url is required".into());
                };
                let url = url.to_string();
                match args.pos(1) {
                    Some(folder) => self.bookmark_move(&url, &unquote(folder)),
                    None => self.ask_move(url),
                }
            }
            "bookmark-folder-new" => {
                let Some(folder) = args.pos(0) else {
                    return self.error("bookmark-folder-new: folder is required".into());
                };
                let folder = urlmarks::normalize_folder(&unquote(folder));
                match self.urlmarks.bookmarks.create_folder(&folder) {
                    Ok(()) => {
                        if self.save_bookmarks() {
                            self.info(format!("Created folder {folder}"));
                        }
                    }
                    Err(e) => self.error(e.to_string()),
                }
            }
            "bookmark-folder-rename" => {
                let (Some(old), Some(new)) = (args.pos(0), args.pos(1)) else {
                    return self.error("bookmark-folder-rename: old and new are required".into());
                };
                let (old, new) = (
                    urlmarks::normalize_folder(&unquote(old)),
                    urlmarks::normalize_folder(&unquote(new)),
                );
                match self.urlmarks.bookmarks.rename_folder(&old, &new) {
                    Ok(n) => {
                        if self.save_bookmarks() {
                            self.info(format!(
                                "Renamed folder {old} to {new} ({n} bookmarks moved)"
                            ));
                        }
                    }
                    Err(e) => self.error(e.to_string()),
                }
            }
            "bookmark-folder-del" => {
                let Some(folder) = args.pos(0) else {
                    return self.error("bookmark-folder-del: folder is required".into());
                };
                let folder = urlmarks::normalize_folder(&unquote(folder));
                let b = &self.urlmarks.bookmarks;
                let n = b.count_in(&folder);
                let subfolders = b.subfolders(&folder).count();
                // A missing folder or the top level: the core refuses and says why.
                let missing = folder.is_empty() || !b.folder_exists(&folder);
                if missing || args.flag("force") || (n == 0 && subfolders == 0) {
                    return self.bookmark_folder_del(&folder);
                }
                let parent = folder_name(urlmarks::parent_folder(&folder)).to_string();
                let what = match (n, subfolders) {
                    (0, s) => format!("Its {s} subfolders move"),
                    (1, 0) => "Its bookmark moves".to_string(),
                    (n, 0) => format!("Its {n} bookmarks move"),
                    (n, s) => format!("Its {n} bookmarks and {s} subfolders move"),
                };
                self.ask_yesno(
                    format!("Delete folder {folder}? {what} to {parent}."),
                    false,
                    Box::new(move |s, yes| {
                        if yes {
                            s.bookmark_folder_del(&folder);
                        }
                    }),
                );
            }
            "bookmark-import" => {
                let format = args.pos(0).unwrap_or("").to_string();
                let path = match args.pos(1).map(unquote) {
                    Some(p) => PathBuf::from(crate::process::expand_user(&p)),
                    None => match default_import_paths(&format)
                        .into_iter()
                        .find(|p| p.exists())
                    {
                        Some(p) => p,
                        None if format == "firefox-html" => {
                            return self.error(
                                "bookmark-import firefox-html: give the path of the exported \
                                 bookmarks HTML file"
                                    .into(),
                            );
                        }
                        None => {
                            return self.error(format!(
                                "bookmark-import {format}: no bookmarks file found; give its path"
                            ));
                        }
                    },
                };
                self.bookmark_import(format, path);
            }
            "quickmark-add" => {
                let (Some(url), Some(name)) = (args.pos(0), args.pos(1)) else {
                    return self.error("quickmark-add: url and name are required".into());
                };
                let url = self.fuzzy_url(url);
                let name = name.to_string();
                self.quickmark_add(url, name);
            }
            "quickmark-save" => {
                let url = self.current_url_for_marks();
                if url.is_empty() {
                    return self.error("No URL to save".into());
                }
                self.ask(Prompt {
                    title: format!("Add quickmark: Please enter a quickmark name for {url}"),
                    kind: PromptKind::Text {
                        default: String::new(),
                        suggest: None,
                        on_answer: Box::new(move |s, answer| {
                            if let Some(name) = answer {
                                s.quickmark_add(url, name.trim().to_string());
                            }
                        }),
                    },
                });
            }
            "quickmark-del" => {
                if args.flag("all") {
                    self.urlmarks.quickmarks.clear();
                    self.save_quickmarks();
                    return self.info("All quickmarks deleted.".into());
                }
                let name = match args.pos(0) {
                    Some(n) => n.to_string(),
                    None => {
                        let url = self.current_url_for_marks();
                        match self.urlmarks.quickmarks.get_by_url(&url) {
                            Ok(n) => n.to_string(),
                            Err(e) => return self.error(e.to_string()),
                        }
                    }
                };
                match self.urlmarks.quickmarks.delete(&name) {
                    Ok(()) => {
                        self.save_quickmarks();
                        self.info(format!("Removed quickmark {name}"));
                    }
                    Err(e) => self.error(e.to_string()),
                }
            }
            "quickmark-load" => {
                let Some(name) = args.pos(0) else {
                    return self.error("quickmark-load: name is required".into());
                };
                let url = match self.urlmarks.quickmarks.get(name) {
                    Ok(u) => u.to_string(),
                    Err(e) => return self.error(e.to_string()),
                };
                self.open_mark(
                    &url,
                    args.flag("tab"),
                    args.flag("bg"),
                    args.flag("window"),
                    "quickmark-load",
                );
            }
            "quickmarks-reload" => {
                self.urlmarks.quickmarks = Urlmarks::read_quickmarks();
                let n = self.urlmarks.quickmarks.len();
                self.info(format!("Reloaded {n} quickmarks."));
            }
            other => self.error(format!("{other}: not implemented yet")),
        }
    }

    fn bookmark_folder_del(&mut self, folder: &str) {
        match self.urlmarks.bookmarks.delete_folder(folder) {
            Ok(n) => {
                if !self.save_bookmarks() {
                    return;
                }
                let parent = folder_name(urlmarks::parent_folder(folder));
                if n == 0 {
                    self.info(format!("Deleted folder {folder}"));
                } else {
                    self.info(format!(
                        "Deleted folder {folder}; {n} bookmarks moved to {parent}"
                    ));
                }
            }
            Err(e) => self.error(e.to_string()),
        }
    }

    /// Read and parse the file on a thread, merge on the main thread.
    fn bookmark_import(&mut self, format: String, path: PathBuf) {
        self.info(format!(
            "Importing {format} bookmarks from {}",
            path.display()
        ));
        std::thread::spawn(move || {
            let parsed = std::fs::read(&path)
                .map_err(|e| {
                    // macOS guards other apps' data (TCC): say how to get past it.
                    let hint = if e.kind() == std::io::ErrorKind::PermissionDenied
                        && cfg!(target_os = "macos")
                    {
                        "; macOS blocks reading another app's data: allow Ermine in System \
                         Settings > Privacy & Security (App Management or Full Disk Access), \
                         or export the bookmarks to HTML (chrome://bookmarks, menu, Export) \
                         and run :bookmark-import firefox-html FILE"
                    } else {
                        ""
                    };
                    format!("{}: {e}{hint}", path.display())
                })
                .and_then(|bytes| {
                    let text = String::from_utf8_lossy(&bytes);
                    match format.as_str() {
                        "chrome" => urlmarks::parse_chrome(&text),
                        "firefox-html" => Ok(urlmarks::parse_netscape(&text)),
                        "qutebrowser" => Ok(urlmarks::parse_qutebrowser(&text)),
                        other => Err(format!("unknown format {other}")),
                    }
                });
            call_on_main(move |s| match parsed {
                Ok(_) if s.bookmarks_locked() => {}
                Ok(imported) => {
                    let report = s.urlmarks.bookmarks.import(imported, &now_rfc3339());
                    tracing::info!(
                        imported = report.imported,
                        skipped = report.skipped,
                        folders = report.folders.len(),
                        "bookmark-import {format}"
                    );
                    if report.imported == 0 && report.new_folders == 0 {
                        return s.info(report.to_string());
                    }
                    if s.save_bookmarks() {
                        s.info(report.to_string());
                    }
                }
                Err(e) => s.error(format!("bookmark-import {format}: {e}")),
            });
        });
    }

    /// `ermine://bookmarks/do?cmd=...&token=...` (and `ermine://tabs/do`): run a command
    /// for a link on that page, then show the page again. `initiator` is the URL of the
    /// frame the request came from. Refused unless that frame shows an `ermine://`/`qute://`
    /// page, the token is this run's and the command is one the page may run
    /// (`PAGE_ACTIONS`, `TABS_ACTIONS`), so a web page can neither forge nor replay an
    /// action. Either way the answer is a redirect.
    pub fn page_action(&mut self, page: &str, query: &str, initiator: &str) -> crate::scheme::Page {
        let back = crate::scheme::Page::redirect(&format!("ermine://{page}"));
        // A refusal redirects too: an action URL never commits in a tab, so a reload or
        // Back can never resend one from an `ermine://` frame.
        let refused = crate::scheme::Page::redirect(&format!("ermine://{page}/refused"));
        let allowed = match page {
            "tabs" => TABS_ACTIONS,
            "themes" => THEMES_ACTIONS,
            "passwords" => super::passwords::PASSWORDS_ACTIONS,
            _ => PAGE_ACTIONS,
        };
        let param = |name: &str| {
            query
                .split('&')
                .find_map(|kv| kv.strip_prefix(name)?.strip_prefix('='))
                .map(percent_decode)
                .unwrap_or_default()
        };
        if !action_permitted(initiator, &param("token"), &self.urlmarks.token) {
            tracing::warn!(initiator, page, "page action refused");
            return refused;
        }
        let cmd = param("cmd");
        if !one_page_command(
            &cmd,
            allowed,
            &self.core.registry,
            &self.core.parser_config,
            self.core.modeman.mode,
        ) {
            tracing::warn!(
                cmd = cmd.split_whitespace().next().unwrap_or_default(),
                page,
                "page action refused: not one command of that page"
            );
            return refused;
        }
        tracing::debug!(
            cmd = cmd.split_whitespace().next().unwrap_or_default(),
            page,
            "page action"
        );
        self.run_command_line(&cmd, None);
        back
    }

    /// `hints.*` as the bookmark picker's labels use them: letters (word hints have no
    /// words to take here) or numbers.
    fn jump_settings(&self) -> HintSettings {
        let cfg = &self.core.config;
        HintSettings {
            mode: match HintMode::parse(&cfg.get_string("hints.mode")) {
                Some(HintMode::Number) => HintMode::Number,
                _ => HintMode::Letter,
            },
            chars: cfg.get_string("hints.chars"),
            min_chars: cfg.get_int("hints.min_chars").max(1) as usize,
            scatter: cfg.get_bool("hints.scatter"),
            ..HintSettings::default()
        }
    }

    /// What to type for every bookmark, folder and quickmark (`ermine://bookmarks`).
    pub(super) fn jump_key_paths(&self) -> bookmark_jump::KeyPaths {
        bookmark_jump::key_paths(
            &self.urlmarks.bookmarks,
            self.urlmarks.quickmarks.len(),
            &self.jump_settings(),
        )
    }

    /// `:bookmark-jump`: the picker, as a prompt (so it queues behind another one and
    /// Escape closes it like any prompt).
    fn jump_open(&mut self, tab: bool, bg: bool, window: bool) {
        if let Some(why) = &self.urlmarks.broken {
            return self.error(format!("Bookmarks not loaded: {why}"));
        }
        // One picker at a time: a second one would queue behind it as a prompt and show
        // the bookmarks as they were when it was asked for.
        let is_jump = |p: &Prompt| matches!(p.kind, PromptKind::Jump { .. });
        if self.active_prompt.as_ref().is_some_and(is_jump) || self.prompts.iter().any(is_jump) {
            return;
        }
        let picker = Picker::new(
            self.urlmarks.bookmarks.clone(),
            bookmark_jump::quickmark_pairs(&self.urlmarks.quickmarks),
            self.jump_settings(),
            tab,
        );
        if picker.is_empty() {
            let add = self
                .first_key("normal", "bookmark-add")
                .unwrap_or_else(|| ":bookmark-add".into());
            return self.error(format!("No bookmarks yet: {add} bookmarks the page"));
        }
        let labels: Vec<&str> = picker.visible().iter().map(|r| r.label.as_str()).collect();
        tracing::info!(rows = labels.len(), ?labels, "bookmark-jump: top level");
        self.ask(Prompt {
            title: format!("{}\n{}", picker.title(), jump_hint(&picker)),
            kind: PromptKind::Jump {
                picker: Box::new(picker),
                bg,
                window,
            },
        });
    }

    /// A key while the picker is the active prompt: label characters, Backspace and
    /// Return (with or without Shift). Escape, Tab and the arrows go on to the prompt
    /// bindings. Runs synchronously from `chrome_key` (both platforms' key paths).
    pub(super) fn jump_key(&mut self, ev: &CoreKeyEvent) -> bool {
        let Some(Prompt {
            kind: PromptKind::Jump { picker, .. },
            ..
        }) = &mut self.active_prompt
        else {
            return false;
        };
        let mods = Modifiers(ev.modifiers.0 & !Modifiers::KEYPAD.0);
        if !(mods.is_empty() || mods == Modifiers::SHIFT) {
            return false;
        }
        let step = if ev.key == Key::BACKSPACE {
            picker.backspace()
        } else if ev.key == Key::RETURN || ev.key == Key::ENTER {
            picker.accept(mods == Modifiers::SHIFT)
        } else {
            let mut chars = ev.text.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) if !c.is_control() => picker.type_char(c),
                _ => return false,
            }
        };
        self.jump_step(step);
        true
    }

    /// `prompt-accept [TEXT]` while the picker is open: TEXT typed as labels, else the
    /// selected row (as Return).
    pub(super) fn jump_accept(&mut self, value: Option<String>) {
        let Some(Prompt {
            kind: PromptKind::Jump { picker, .. },
            ..
        }) = &mut self.active_prompt
        else {
            return;
        };
        let step = match value {
            Some(v) => picker.answer(&v),
            None => picker.accept(false),
        };
        self.jump_step(step);
    }

    fn jump_step(&mut self, step: Step) {
        match step {
            Step::Stay => {}
            Step::Error(e) => self.error(e),
            Step::Open { url, tab } => return self.jump_done(url, tab),
        }
        let Some(Prompt {
            kind: PromptKind::Jump { picker, .. },
            ..
        }) = &self.active_prompt
        else {
            return;
        };
        let (title, hint, typed) = (picker.title(), jump_hint(picker), picker.input_text());
        if let Some(v) = &mut self.state.prompt {
            v.title = title;
            v.hint = hint;
        }
        self.state.cmdline = typed;
        self.sync_prompt_choices();
        self.request_redraw();
    }

    /// A bookmark was picked: close the picker, then open it (as `bookmark-load` would).
    fn jump_done(&mut self, url: String, tab: bool) {
        let Some(Prompt {
            kind: PromptKind::Jump { bg, window, .. },
            ..
        }) = self.active_prompt.take()
        else {
            return;
        };
        tracing::debug!(url, tab, bg, window, "bookmark-jump: picked");
        self.state.cmdline.clear();
        self.state.prompt = None;
        self.state.completion = None;
        self.prompt_completion = None;
        self.relayout();
        let _ = self
            .core
            .modeman
            .leave(KeyMode::Prompt, "bookmark picked", true);
        self.process_mode_events();
        self.open_mark(&url, tab, bg, window, "bookmark-jump");
        self.show_next_prompt();
        if self.active_prompt.is_none() && self.core.modeman.mode != KeyMode::Command {
            self.focus_page();
        }
        self.request_redraw();
    }

    /// `:bookmark-key KEY` for the bookmark of `url` (`""` removes the key).
    fn bookmark_set_key(&mut self, url: &str, key: &str) {
        if self.bookmarks_locked() {
            return;
        }
        let key = key.trim();
        if let Err(e) = self.urlmarks.bookmarks.set_key(url, key) {
            return self.error(e.to_string());
        }
        if !self.save_bookmarks() {
            return;
        }
        let title = self.urlmarks.bookmarks.get(url).map_or("", |b| &b.title);
        let title = short_title(title, url);
        let path = self.jump_key_paths().bookmarks.remove(url);
        let keys = match (self.first_key("normal", "bookmark-jump"), path) {
            (Some(k), Some(p)) => format!("{k} {}", p.join(" ")),
            (None, Some(p)) => format!(":bookmark-jump, then {}", p.join(" ")),
            (_, None) => ":bookmark-jump".to_string(),
        };
        if key.is_empty() {
            self.info(format!("Removed the key of \"{title}\"; {keys} opens it"));
        } else {
            self.info(format!("{keys} opens \"{title}\""));
        }
    }

    /// `quickmark_add` in qutebrowser: an existing name asks before being overwritten.
    fn quickmark_add(&mut self, url: String, name: String) {
        if name.is_empty() {
            return self.error("Can't set mark with empty name!".into());
        }
        if url.is_empty() {
            return self.error("Can't set mark with empty URL!".into());
        }
        if self.urlmarks.quickmarks.contains(&name)
            && self.urlmarks.quickmarks.get(&name).ok() != Some(url.as_str())
        {
            self.ask_yesno(
                format!("Override existing quickmark {name}?"),
                true,
                Box::new(move |s, yes| {
                    if yes {
                        s.set_quickmark(&name, &url);
                    }
                }),
            );
            return;
        }
        self.set_quickmark(&name, &url);
    }

    fn set_quickmark(&mut self, name: &str, url: &str) {
        match self.urlmarks.quickmarks.add(name, url) {
            Ok(()) => {
                self.save_quickmarks();
                self.info(format!("Added quickmark {name} for {url}"));
            }
            Err(e) => self.error(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens() {
        let t = new_token();
        assert_eq!(t.len(), 32);
        assert!(t.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(t, new_token(), "a fresh token each time");
        assert!(token_matches(&t, &t));
        assert!(!token_matches("", ""), "an empty token never matches");
        assert!(!token_matches(&t[..31], &t));
        let mut other = t.clone().into_bytes();
        other[31] = if other[31] == b'0' { b'1' } else { b'0' };
        assert!(!token_matches(std::str::from_utf8(&other).unwrap(), &t));
    }

    #[test]
    fn action_gate() {
        let t = new_token();
        assert!(action_permitted("ermine://bookmarks/", &t, &t));
        assert!(action_permitted("qute://tabs", &t, &t));
        assert!(!action_permitted("https://evil.example/", &t, &t));
        assert!(
            !action_permitted("", &t, &t),
            "a typed or external URL has no initiator"
        );
        assert!(!action_permitted("ermine://bookmarks/", "guess", &t));
        assert!(!action_permitted("ermine://bookmarks/", &new_token(), &t));
    }

    #[test]
    fn page_commands() {
        let reg = ermine_core::commands::builtin_commands();
        let cfg = ermine_core::command::ParserConfig::default();
        let one = |cmd: &str, allowed: &[&str]| {
            one_page_command(cmd, allowed, &reg, &cfg, KeyMode::Normal)
        };
        assert!(one("bookmark-del https://a.example/", PAGE_ACTIONS));
        assert!(one(
            "cmd-set-text -s :bookmark-move https://a.example/",
            PAGE_ACTIONS
        ));
        assert!(one("bookmark-folder-del \"Work stuff\"", PAGE_ACTIONS));
        // "move" asks for the folder; "new folder" presets the command line.
        assert!(one("bookmark-move https://a.example/", PAGE_ACTIONS));
        // "key" asks for the bookmark's own key.
        assert!(one("bookmark-key --url https://a.example/", PAGE_ACTIONS));
        assert!(!one(
            "bookmark-key --url https://evil.example/;;quit",
            PAGE_ACTIONS
        ));
        assert!(!one(
            "bookmark-move https://evil.example/;;quit",
            PAGE_ACTIONS
        ));
        assert!(one("cmd-set-text -s :bookmark-folder-new ", PAGE_ACTIONS));
        assert!(one("tab-select 2.3", TABS_ACTIONS));
        // The themes page sets the theme and nothing else.
        assert!(one("set colors.theme nord", THEMES_ACTIONS));
        assert!(!one("set colors.theme no-such-theme", THEMES_ACTIONS));
        assert!(!one("set -t colors.theme nord", THEMES_ACTIONS));
        assert!(!one("set content.javascript.enabled true", THEMES_ACTIONS));
        assert!(!one("set colors.theme nord;;quit", THEMES_ACTIONS));
        assert!(!one("tab-select 2", THEMES_ACTIONS));
        assert!(!one("set colors.theme nord", TABS_ACTIONS));
        assert!(!one("set colors.theme nord", PAGE_ACTIONS));
        // A bookmark URL or folder name carrying a second command.
        assert!(!one(
            "bookmark-del https://evil.example/;;quit",
            PAGE_ACTIONS
        ));
        assert!(!one(
            "bookmark-folder-del x ;; spawn touch /tmp/x",
            PAGE_ACTIONS
        ));
        assert!(!one(
            "bookmark-del https://evil.example/{clipboard}",
            PAGE_ACTIONS
        ));
        assert!(!one("spawn touch /tmp/x", PAGE_ACTIONS));
        assert!(!one("bookmark-del https://a.example/", TABS_ACTIONS));
        assert!(!one("", PAGE_ACTIONS));
    }

    #[test]
    fn percent_round_trip() {
        let s = "bookmark-move https://a.example/?q=1&b=2 Work/Jira \"x\"";
        let enc = percent_encode(s);
        assert!(!enc.contains(['&', ' ', '=', '"', '/']));
        assert_eq!(percent_decode(&enc), s);
        assert_eq!(percent_decode("a+b%2"), "a b%2");
        assert_eq!(unquote("\"Other bookmarks\""), "Other bookmarks");
        assert_eq!(unquote("Work"), "Work");
    }
}
