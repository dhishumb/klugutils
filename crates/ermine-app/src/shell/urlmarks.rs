//! Quickmarks and bookmarks in the shell: the files under `~/.ermine`, the
//! `bookmark-*` / `quickmark-*` commands and the `bookmark-list` page. The data structures
//! and their file formats are `ermine_core::urlmarks`.

use super::*;
use ermine_core::urlmarks::{Bookmarks, Quickmarks};
use std::path::PathBuf;

pub struct Urlmarks {
    pub quickmarks: Quickmarks,
    pub bookmarks: Bookmarks,
}

fn quickmarks_path() -> PathBuf {
    crate::ermine_dir().join("quickmarks")
}

fn bookmarks_path() -> PathBuf {
    crate::ermine_dir().join("bookmarks").join("urls")
}

impl Urlmarks {
    /// Read both files (missing files mean no marks). Same layout as qutebrowser's config
    /// directory, so its `quickmarks` and `bookmarks/urls` can be copied over.
    pub fn load() -> Self {
        Self {
            quickmarks: Self::read_quickmarks(),
            bookmarks: Self::read_bookmarks(),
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

    fn read_bookmarks() -> Bookmarks {
        let text = std::fs::read_to_string(bookmarks_path()).unwrap_or_default();
        Bookmarks::parse(&text)
    }
}

/// Write `text` to `path` off the main thread (the files are tiny, but the main thread
/// never does file I/O).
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

impl Shell {
    fn save_quickmarks(&self) {
        write_file(quickmarks_path(), self.urlmarks.quickmarks.to_text());
    }

    fn save_bookmarks(&self) {
        write_file(bookmarks_path(), self.urlmarks.bookmarks.to_text());
    }

    /// The current page's URL without a password, as qutebrowser stores bookmarks.
    fn current_url_for_marks(&self) -> String {
        hints::strip_password(&self.state.url)
    }

    /// `open` semantics shared by `bookmark-load` / `quickmark-load`.
    fn open_mark(&mut self, url: &str, tab: bool, bg: bool, window: bool, name: &str) {
        if window {
            let _ = name;
            return self.open_window(vec![url.to_string()], 0, self.private);
        }
        if tab || bg {
            let pos = self.new_tab_index(false);
            self.open_tab(url, bg, pos);
        } else {
            self.navigate(url);
        }
    }

    pub(super) fn cmd_urlmark(&mut self, inv: &Invocation) {
        let args = &inv.args;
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
                match self
                    .urlmarks
                    .bookmarks
                    .add(&url, &title, args.flag("toggle"))
                {
                    Ok(true) => {
                        self.save_bookmarks();
                        self.info(format!("Bookmarked {url}"));
                    }
                    Ok(false) => {
                        self.save_bookmarks();
                        self.info(format!("Removed bookmark {url}"));
                    }
                    Err(e) => self.error(e.to_string()),
                }
            }
            "bookmark-del" => {
                if args.flag("all") {
                    self.urlmarks.bookmarks.clear();
                    self.save_bookmarks();
                    return self.info("All bookmarks deleted.".into());
                }
                let url = match args.pos(0) {
                    Some(u) => u.to_string(),
                    None => self.current_url_for_marks(),
                };
                match self.urlmarks.bookmarks.delete(&url) {
                    Ok(()) => {
                        self.save_bookmarks();
                        self.info(format!("Removed bookmark {url}"));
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
                            self.save_bookmarks();
                            self.info(format!("Removed bookmark {raw}"));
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
            "bookmarks-reload" => {
                self.urlmarks.bookmarks = Urlmarks::read_bookmarks();
                let n = self.urlmarks.bookmarks.len();
                self.info(format!("Reloaded {n} bookmarks."));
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
