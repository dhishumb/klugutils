//! Quickmarks and bookmarks, ported from qutebrowser's `browser/urlmarks.py`, keeping its
//! error texts. Quickmarks round-trip through qutebrowser's `name url` lines. Bookmarks
//! have folders (a path like `Work/Jira`), so they live in `bookmarks.toml`; qutebrowser's
//! `bookmarks/urls` is read once as a migration. The importers for Chrome's JSON, the
//! Netscape HTML every browser exports and qutebrowser's file are pure parsers here. No
//! I/O: the shell reads and writes the files.

use std::collections::{HashMap, HashSet};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// `bookmark-add` for a URL that is already bookmarked (without `--toggle`).
    AlreadyExists,
    /// A quickmark (by name or for a URL) or bookmark that does not exist.
    DoesNotExist(String),
    /// Empty name or URL.
    Invalid(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::AlreadyExists => write!(f, "Bookmark already exists!"),
            Error::DoesNotExist(msg) | Error::Invalid(msg) => f.write_str(msg),
        }
    }
}

/// `name url` per line; the name may contain spaces (the URL is split off from the right).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Quickmarks {
    marks: Vec<(String, String)>,
}

impl Quickmarks {
    /// Parse a quickmarks file. Malformed lines are skipped and reported.
    pub fn parse(text: &str) -> (Self, Vec<String>) {
        let mut marks = Self::default();
        let mut errors = Vec::new();
        // `set` for every line, with the lookup by name in a map: a later line for the
        // same name overwrites the earlier one in its place.
        let mut index: HashMap<String, usize> = HashMap::new();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            match line.rsplit_once(char::is_whitespace) {
                Some((name, url)) if !name.trim().is_empty() => {
                    let name = name.trim();
                    match index.get(name) {
                        Some(&i) => marks.marks[i].1 = url.to_string(),
                        None => {
                            index.insert(name.to_string(), marks.marks.len());
                            marks.marks.push((name.to_string(), url.to_string()));
                        }
                    }
                }
                _ => errors.push(format!("Invalid quickmark '{line}'")),
            }
        }
        (marks, errors)
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for (name, url) in &self.marks {
            out.push_str(name);
            out.push(' ');
            out.push_str(url);
            out.push('\n');
        }
        out
    }

    /// `(name, url)` in file order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.marks.iter().map(|(n, u)| (n.as_str(), u.as_str()))
    }

    pub fn len(&self) -> usize {
        self.marks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.marks.is_empty()
    }

    pub fn contains(&self, name: &str) -> bool {
        self.marks.iter().any(|(n, _)| n == name)
    }

    /// The URL of quickmark `name`.
    pub fn get(&self, name: &str) -> Result<&str, Error> {
        self.marks
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, u)| u.as_str())
            .ok_or_else(|| Error::DoesNotExist(format!("Quickmark '{name}' does not exist!")))
    }

    /// The (first) quickmark name for `url`.
    pub fn get_by_url(&self, url: &str) -> Result<&str, Error> {
        self.marks
            .iter()
            .find(|(_, u)| u == url)
            .map(|(n, _)| n.as_str())
            .ok_or_else(|| Error::DoesNotExist(format!("Quickmark for '{url}' not found!")))
    }

    /// Add or overwrite a quickmark, keeping an existing one's position.
    pub fn set(&mut self, name: &str, url: &str) {
        match self.marks.iter_mut().find(|(n, _)| n == name) {
            Some(entry) => entry.1 = url.to_string(),
            None => self.marks.push((name.to_string(), url.to_string())),
        }
    }

    /// Validate and add (`quickmark_add` in qutebrowser).
    pub fn add(&mut self, name: &str, url: &str) -> Result<(), Error> {
        if name.is_empty() {
            return Err(Error::Invalid("Can't set mark with empty name!".into()));
        }
        if url.is_empty() {
            return Err(Error::Invalid("Can't set mark with empty URL!".into()));
        }
        self.set(name, url);
        Ok(())
    }

    pub fn delete(&mut self, name: &str) -> Result<(), Error> {
        let before = self.marks.len();
        self.marks.retain(|(n, _)| n != name);
        if self.marks.len() == before {
            Err(Error::DoesNotExist(format!(
                "Quickmark '{name}' not found!"
            )))
        } else {
            Ok(())
        }
    }

    pub fn clear(&mut self) {
        self.marks.clear();
    }
}

/// One bookmark. `folder` is a path like `Work/Jira`; the empty path is the top level.
/// `added` is an RFC 3339 date (`2026-10-28T09:30:00Z`), empty when unknown. `key` is
/// the label the user chose for it in `:bookmark-jump` (`:bookmark-key`), empty when the
/// picker generates one; keys are unique per folder (see [`check_key`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bookmark {
    pub url: String,
    pub title: String,
    pub folder: String,
    pub added: String,
    pub key: String,
}

/// The longest key `:bookmark-key` takes, in characters.
pub const MAX_KEY_LEN: usize = 8;

/// Why `key` can't be a bookmark key, if it can't: it is typed in `:bookmark-jump`, so
/// no spaces, no `/` (which starts the filter), no capitals (Shift opens a new tab) and
/// at most [`MAX_KEY_LEN`] characters.
pub fn check_key(key: &str) -> Result<(), Error> {
    let bad = |why: &str| Err(Error::Invalid(format!("Invalid key '{key}': {why}")));
    if key.is_empty() {
        return bad("empty");
    }
    if key.chars().count() > MAX_KEY_LEN {
        return bad(&format!("longer than {MAX_KEY_LEN} characters"));
    }
    if key.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return bad("no spaces");
    }
    if key.contains('/') {
        return bad("'/' starts the filter");
    }
    if key.chars().any(char::is_uppercase) {
        return bad("lowercase only (Shift opens the bookmark in a new tab)");
    }
    Ok(())
}

/// Two labels clash when one is a prefix of the other: typing the shorter one fires it
/// before the longer one can be finished.
pub fn keys_clash(a: &str, b: &str) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

impl Bookmark {
    /// `Folder › title` for completion and the start page; the title alone at the top level.
    pub fn label(&self) -> String {
        if self.folder.is_empty() {
            self.title.clone()
        } else {
            format!("{} \u{203a} {}", self.folder, self.title)
        }
    }
}

/// What `Bookmarks::add` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Added {
    /// Added; `new_folder` when the folder had to be created.
    Added { new_folder: bool },
    /// `--toggle` on an existing bookmark removed it.
    Removed,
}

/// Bookmarks with folders, stored as `bookmarks.toml`. Bookmarks keep insertion order;
/// `folders` lists every folder (ancestors before descendants when created here), in the
/// order they appeared, so an import keeps the source's folder order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bookmarks {
    marks: Vec<Bookmark>,
    folders: Vec<String>,
}

/// How deep a folder may nest. Every ancestor of a folder is kept as a full path, so a
/// path of d levels costs d squared; deeper paths keep their first `MAX_FOLDER_DEPTH`
/// levels (so deeper folders merge into the deepest one kept).
pub const MAX_FOLDER_DEPTH: usize = 32;

/// `Work//Jira/ ` -> `Work/Jira`: segments trimmed, empty ones dropped, at most
/// [`MAX_FOLDER_DEPTH`] of them. `""` and `"/"` are the top level.
pub fn normalize_folder(path: &str) -> String {
    path.split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .take(MAX_FOLDER_DEPTH)
        .collect::<Vec<_>>()
        .join("/")
}

/// The parent of a folder path (`""` for a top-level folder).
pub fn parent_folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(p, _)| p)
}

/// `path` is `folder` or lies below it.
fn in_folder(path: &str, folder: &str) -> bool {
    path == folder
        || (path.len() > folder.len()
            && path.starts_with(folder)
            && path.as_bytes()[folder.len()] == b'/')
}

/// `path` with its `from` prefix replaced by `to` (`path` must be in `from`).
fn rebase(path: &str, from: &str, to: &str) -> String {
    let rest = &path[from.len()..];
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    match (to.is_empty(), rest.is_empty()) {
        (true, _) => rest.to_string(),
        (false, true) => to.to_string(),
        // Moved under a deeper folder, it may now nest too deep.
        (false, false) => normalize_folder(&format!("{to}/{rest}")),
    }
}

/// `Work/Jira`, or `the top level` for the empty path.
pub fn folder_or_top(folder: &str) -> &str {
    if folder.is_empty() {
        "the top level"
    } else {
        folder
    }
}

fn folder_not_found(path: &str) -> Error {
    Error::DoesNotExist(format!("Folder '{path}' not found!"))
}

impl Bookmarks {
    /// qutebrowser's `bookmarks/urls` (`url title` per line), everything at the top level,
    /// each dated `added`.
    pub fn from_qutebrowser(text: &str, added: &str) -> Self {
        let mut marks = Self::default();
        marks.import(parse_qutebrowser(text), added);
        marks
    }

    /// Parse `bookmarks.toml`. A file that is not TOML is an error (the caller must not
    /// overwrite it); entries without a URL are skipped and reported.
    pub fn from_toml(text: &str) -> Result<(Self, Vec<String>), String> {
        let doc: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut marks = Self::default();
        let mut warnings = Vec::new();
        // Folders and URLs read so far, so a large file loads in linear time.
        let mut known = HashSet::new();
        let mut urls = HashSet::new();
        // The keys taken per folder, so a clash in a hand edit drops the later key.
        let mut keys: HashMap<String, Vec<String>> = HashMap::new();
        let text_of = |t: &toml::Table, key: &str| -> String {
            match t.get(key) {
                Some(toml::Value::String(s)) => s.clone(),
                Some(toml::Value::Datetime(d)) => d.to_string(),
                _ => String::new(),
            }
        };
        if let Some(folders) = doc.get("folder").and_then(|v| v.as_array()) {
            for f in folders {
                match f.as_table().map(|t| normalize_folder(&text_of(t, "path"))) {
                    Some(path) if !path.is_empty() => {
                        marks.ensure_folder_in(&path, &mut known);
                    }
                    _ => warnings.push(format!("bookmarks.toml: [[folder]] without a path: {f}")),
                }
            }
        }
        if let Some(entries) = doc.get("bookmark").and_then(|v| v.as_array()) {
            for e in entries {
                let Some(t) = e.as_table() else {
                    warnings.push(format!("bookmarks.toml: not a table: {e}"));
                    continue;
                };
                let url = text_of(t, "url");
                if url.is_empty() {
                    warnings.push("bookmarks.toml: [[bookmark]] without a url skipped".into());
                    continue;
                }
                if !urls.insert(url.clone()) {
                    warnings.push(format!("bookmarks.toml: duplicate {url} skipped"));
                    continue;
                }
                let folder = normalize_folder(&text_of(t, "folder"));
                marks.ensure_folder_in(&folder, &mut known);
                let mut key = text_of(t, "key");
                if !key.is_empty() {
                    let why = match check_key(&key) {
                        Err(e) => Some(e.to_string()),
                        Ok(()) => keys
                            .get(&folder)
                            .and_then(|taken: &Vec<String>| {
                                taken.iter().find(|k| keys_clash(k, &key))
                            })
                            .map(|k| {
                                format!("it clashes with key '{k}' in {}", folder_or_top(&folder))
                            }),
                    };
                    match why {
                        Some(why) => {
                            warnings.push(format!("bookmarks.toml: key of {url} dropped: {why}"));
                            key.clear();
                        }
                        None => keys.entry(folder.clone()).or_default().push(key.clone()),
                    }
                }
                marks.marks.push(Bookmark {
                    url,
                    title: text_of(t, "title"),
                    folder,
                    added: text_of(t, "added"),
                    key,
                });
            }
        }
        Ok((marks, warnings))
    }

    /// `bookmarks.toml`: every folder as `[[folder]] path` (in display order, so empty
    /// folders survive), then every bookmark as `[[bookmark]] url, title, folder, added`
    /// and `key` when one is set.
    pub fn to_toml(&self) -> String {
        let quote = |s: &str| toml::Value::String(s.to_string()).to_string();
        let mut out = String::from(
            "# Ermine bookmarks. [[folder]] keeps folders (and their order), [[bookmark]] the\n\
             # bookmarks; folder is a path like \"Work/Jira\", \"\" is the top level.\n",
        );
        for f in &self.folders {
            out.push_str(&format!("\n[[folder]]\npath = {}\n", quote(f)));
        }
        for b in &self.marks {
            out.push_str(&format!(
                "\n[[bookmark]]\nurl = {}\ntitle = {}\nfolder = {}\n",
                quote(&b.url),
                quote(&b.title),
                quote(&b.folder)
            ));
            if !b.added.is_empty() {
                let added = match b.added.parse::<toml::value::Datetime>() {
                    Ok(d) => d.to_string(),
                    Err(_) => quote(&b.added),
                };
                out.push_str(&format!("added = {added}\n"));
            }
            // Only when set: a file without keys is what 1.16 and earlier wrote.
            if !b.key.is_empty() {
                out.push_str(&format!("key = {}\n", quote(&b.key)));
            }
        }
        out
    }

    /// Bookmarks in file order.
    pub fn iter(&self) -> impl Iterator<Item = &Bookmark> {
        self.marks.iter()
    }

    pub fn as_slice(&self) -> &[Bookmark] {
        &self.marks
    }

    /// Every folder (not the top level), in display order.
    pub fn folders(&self) -> &[String] {
        &self.folders
    }

    /// The folders directly under `parent` (`""` for the top level), in display order.
    pub fn subfolders<'a>(&'a self, parent: &'a str) -> impl Iterator<Item = &'a String> + 'a {
        self.folders
            .iter()
            .filter(move |f| parent_folder(f) == parent)
    }

    pub fn len(&self) -> usize {
        self.marks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.marks.is_empty()
    }

    pub fn contains(&self, url: &str) -> bool {
        self.marks.iter().any(|b| b.url == url)
    }

    pub fn get(&self, url: &str) -> Option<&Bookmark> {
        self.marks.iter().find(|b| b.url == url)
    }

    /// The top level always exists.
    pub fn folder_exists(&self, path: &str) -> bool {
        path.is_empty() || self.folders.iter().any(|f| f == path)
    }

    /// Bookmarks in `folder` and below.
    pub fn count_in(&self, folder: &str) -> usize {
        self.marks
            .iter()
            .filter(|b| in_folder(&b.folder, folder))
            .count()
    }

    /// Bookmarks directly in `folder`.
    pub fn count_directly_in(&self, folder: &str) -> usize {
        self.marks.iter().filter(|b| b.folder == folder).count()
    }

    /// `ensure_folder` for bulk reads: `known` holds every folder in `self.folders`.
    fn ensure_folder_in(&mut self, path: &str, known: &mut HashSet<String>) -> bool {
        if path.is_empty() || known.contains(path) {
            return false;
        }
        let mut prefix = String::new();
        for seg in path.split('/') {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(seg);
            if known.insert(prefix.clone()) {
                self.folders.push(prefix.clone());
            }
        }
        true
    }

    /// Create `path` and its ancestors; true when `path` itself was new.
    fn ensure_folder(&mut self, path: &str) -> bool {
        if self.folder_exists(path) {
            return false;
        }
        let mut prefix = String::new();
        for seg in path.split('/') {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(seg);
            if !self.folders.contains(&prefix) {
                self.folders.push(prefix.clone());
            }
        }
        true
    }

    /// Add a bookmark to `folder` (created when missing). With `toggle`, an existing
    /// bookmark is removed instead; without it an existing one is an error.
    pub fn add(
        &mut self,
        url: &str,
        title: &str,
        folder: &str,
        added: &str,
        toggle: bool,
    ) -> Result<Added, Error> {
        if url.is_empty() {
            return Err(Error::Invalid("Can't set mark with empty URL!".into()));
        }
        if self.contains(url) {
            if toggle {
                self.delete(url)?;
                return Ok(Added::Removed);
            }
            return Err(Error::AlreadyExists);
        }
        let folder = normalize_folder(folder);
        let new_folder = self.ensure_folder(&folder);
        self.marks.push(Bookmark {
            url: url.to_string(),
            title: title.to_string(),
            folder,
            added: added.to_string(),
            key: String::new(),
        });
        Ok(Added::Added { new_folder })
    }

    pub fn delete(&mut self, url: &str) -> Result<(), Error> {
        let before = self.marks.len();
        self.marks.retain(|b| b.url != url);
        if self.marks.len() == before {
            Err(Error::DoesNotExist(format!("Bookmark '{url}' not found!")))
        } else {
            Ok(())
        }
    }

    /// Delete every bookmark and folder.
    pub fn clear(&mut self) {
        self.marks.clear();
        self.folders.clear();
    }

    /// Create an empty folder (with its ancestors), to file bookmarks into later.
    pub fn create_folder(&mut self, path: &str) -> Result<(), Error> {
        let path = normalize_folder(path);
        if path.is_empty() {
            return Err(Error::Invalid("Folder name can't be empty!".into()));
        }
        if !self.ensure_folder(&path) {
            return Err(Error::Invalid(format!("Folder '{path}' already exists!")));
        }
        Ok(())
    }

    /// Move a bookmark to `folder` (created when missing); true when the folder is new.
    pub fn move_to(&mut self, url: &str, folder: &str) -> Result<bool, Error> {
        let folder = normalize_folder(folder);
        if !self.contains(url) {
            return Err(Error::DoesNotExist(format!("Bookmark '{url}' not found!")));
        }
        let key = self.get(url).map_or("", |b| b.key.as_str());
        if !key.is_empty()
            && let Some(other) = self.key_taken(&folder, key, url)
        {
            return Err(Error::Invalid(format!(
                "Can't move it: its key '{key}' clashes with key '{}' of \"{}\" in {}; \
                 change one of them first (:bookmark-key)",
                other.key,
                other.title,
                folder_or_top(&folder)
            )));
        }
        let new_folder = self.ensure_folder(&folder);
        for b in self.marks.iter_mut().filter(|b| b.url == url) {
            b.folder = folder.clone();
        }
        Ok(new_folder)
    }

    /// The bookmark in `folder` (other than `url`) whose key clashes with `key`.
    pub fn key_taken(&self, folder: &str, key: &str, url: &str) -> Option<&Bookmark> {
        self.marks.iter().find(|b| {
            b.folder == folder && b.url != url && !b.key.is_empty() && keys_clash(&b.key, key)
        })
    }

    /// Set (or with `""` clear) the `:bookmark-jump` key of the bookmark of `url`. Refused
    /// when the key is not one ([`check_key`]) or clashes with another key in its folder.
    pub fn set_key(&mut self, url: &str, key: &str) -> Result<(), Error> {
        let key = key.trim();
        let Some(b) = self.get(url) else {
            return Err(Error::DoesNotExist(format!("Bookmark '{url}' not found!")));
        };
        if !key.is_empty() {
            check_key(key)?;
            if let Some(other) = self.key_taken(&b.folder, key, url) {
                return Err(Error::Invalid(format!(
                    "Key '{key}' clashes with key '{}' of \"{}\" in {}",
                    other.key,
                    other.title,
                    folder_or_top(&other.folder)
                )));
            }
        }
        for b in self.marks.iter_mut().filter(|b| b.url == url) {
            b.key = key.to_string();
        }
        Ok(())
    }

    /// Rename (or move) folder `old` to `new`, subfolders included. Returns how many
    /// bookmarks moved. `new` must not exist yet and must not lie inside `old`.
    pub fn rename_folder(&mut self, old: &str, new: &str) -> Result<usize, Error> {
        let (old, new) = (normalize_folder(old), normalize_folder(new));
        if old.is_empty() || new.is_empty() {
            return Err(Error::Invalid("The top level can't be renamed!".into()));
        }
        if !self.folder_exists(&old) {
            return Err(folder_not_found(&old));
        }
        if old == new {
            return Ok(0);
        }
        if in_folder(&new, &old) {
            return Err(Error::Invalid(format!(
                "Can't move folder '{old}' into itself!"
            )));
        }
        if self.folder_exists(&new) {
            return Err(Error::Invalid(format!("Folder '{new}' already exists!")));
        }
        // Keep the renamed folders where they were; new ancestors go to the end.
        let renamed: Vec<String> = self
            .folders
            .iter()
            .map(|f| {
                if in_folder(f, &old) {
                    rebase(f, &old, &new)
                } else {
                    f.clone()
                }
            })
            .collect();
        self.folders.clear();
        for f in renamed {
            let parent = parent_folder(&f).to_string();
            if !parent.is_empty() {
                self.ensure_folder(&parent);
            }
            if !self.folders.contains(&f) {
                self.folders.push(f);
            }
        }
        let mut moved = 0;
        for b in self.marks.iter_mut().filter(|b| in_folder(&b.folder, &old)) {
            b.folder = rebase(&b.folder, &old, &new);
            moved += 1;
        }
        Ok(moved)
    }

    /// Delete folder `path`: its bookmarks and subfolders move up to its parent (merging
    /// with folders of the same name there). Returns how many bookmarks moved.
    pub fn delete_folder(&mut self, path: &str) -> Result<usize, Error> {
        let path = normalize_folder(path);
        if path.is_empty() {
            return Err(Error::Invalid("The top level can't be deleted!".into()));
        }
        if !self.folder_exists(&path) {
            return Err(folder_not_found(&path));
        }
        let parent = parent_folder(&path).to_string();
        let mut folders = Vec::new();
        for f in &self.folders {
            if *f == path {
                continue;
            }
            let f = if in_folder(f, &path) {
                rebase(f, &path, &parent)
            } else {
                f.clone()
            };
            if !folders.contains(&f) {
                folders.push(f);
            }
        }
        self.folders = folders;
        // Keys already in the folders the moved bookmarks merge into stay; a moved
        // bookmark whose key clashes with one there (or with an earlier moved one) loses it.
        let mut taken: HashMap<String, Vec<String>> = HashMap::new();
        for b in self.marks.iter().filter(|b| !in_folder(&b.folder, &path)) {
            if !b.key.is_empty() {
                taken
                    .entry(b.folder.clone())
                    .or_default()
                    .push(b.key.clone());
            }
        }
        let mut moved = 0;
        for b in self
            .marks
            .iter_mut()
            .filter(|b| in_folder(&b.folder, &path))
        {
            b.folder = rebase(&b.folder, &path, &parent);
            moved += 1;
            if !b.key.is_empty() {
                let keys = taken.entry(b.folder.clone()).or_default();
                if keys.iter().any(|k| keys_clash(k, &b.key)) {
                    b.key.clear();
                } else {
                    keys.push(b.key.clone());
                }
            }
        }
        Ok(moved)
    }

    /// Merge parsed bookmarks in, keeping their folders. URLs already present (or repeated
    /// in the source) are skipped; entries without a date get `now`.
    pub fn import(&mut self, imported: Imported, now: &str) -> ImportReport {
        let mut report = ImportReport::default();
        // Lookups in sets, not the lists: an import may bring tens of thousands.
        let mut known: HashSet<String> = self.folders.iter().cloned().collect();
        let mut urls: HashSet<String> = self.marks.iter().map(|b| b.url.clone()).collect();
        let mut counted: HashMap<String, usize> = HashMap::new();
        for f in &imported.folders {
            let f = normalize_folder(f);
            if !f.is_empty() && self.ensure_folder_in(&f, &mut known) {
                report.new_folders += 1;
            }
        }
        for mut b in imported.bookmarks {
            if b.url.is_empty() || !urls.insert(b.url.clone()) {
                report.skipped += 1;
                continue;
            }
            b.folder = normalize_folder(&b.folder);
            if self.ensure_folder_in(&b.folder, &mut known) {
                report.new_folders += 1;
            }
            if b.added.is_empty() {
                b.added = now.to_string();
            }
            match counted.get(&b.folder) {
                Some(&i) => report.folders[i].1 += 1,
                None => {
                    counted.insert(b.folder.clone(), report.folders.len());
                    report.folders.push((b.folder.clone(), 1));
                }
            }
            report.imported += 1;
            self.marks.push(b);
        }
        report
    }
}

/// Bookmarks parsed from another browser's file, before they are merged in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Imported {
    pub bookmarks: Vec<Bookmark>,
    /// Every folder the source has, empty ones included, in source order.
    pub folders: Vec<String>,
}

impl Imported {
    /// Note a folder; repeats are dropped by `dedup_folders` once parsing is done.
    fn folder(&mut self, path: &str) {
        if !path.is_empty() && self.folders.last().is_none_or(|f| f != path) {
            self.folders.push(path.to_string());
        }
    }

    /// Every folder once, where it first appeared.
    fn dedup_folders(mut self) -> Self {
        let mut seen = HashSet::new();
        self.folders.retain(|f| seen.insert(f.clone()));
        self
    }
}

/// What an import did: `folders` counts the imported bookmarks per folder (`""` is the top
/// level), in the order they first appeared.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub imported: usize,
    pub skipped: usize,
    pub new_folders: usize,
    pub folders: Vec<(String, usize)>,
}

impl fmt::Display for ImportReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Imported {} bookmarks", self.imported)?;
        if !self.folders.is_empty() {
            const SHOWN: usize = 6;
            let parts: Vec<String> = self
                .folders
                .iter()
                .take(SHOWN)
                .map(|(folder, n)| {
                    let name = if folder.is_empty() {
                        "top level"
                    } else {
                        folder
                    };
                    format!("{name} {n}")
                })
                .collect();
            let n = self.folders.len();
            let folders = if n == 1 { "folder" } else { "folders" };
            write!(f, " into {n} {folders} ({}", parts.join(", "))?;
            if n > SHOWN {
                write!(f, ", \u{2026}")?;
            }
            write!(f, ")")?;
        }
        if self.skipped > 0 {
            write!(f, "; skipped {} already bookmarked", self.skipped)?;
        }
        Ok(())
    }
}

/// A folder name from another browser as one path segment (a `/` would nest it).
fn segment(name: &str) -> String {
    let name = name.trim().replace('/', "-");
    if name.is_empty() {
        "Untitled".into()
    } else {
        name
    }
}

/// A folder `name` inside `parent`; past [`MAX_FOLDER_DEPTH`] it is `parent` itself, so
/// an importer's paths stay bounded before they are normalised.
fn join(parent: &str, name: &str) -> String {
    if !parent.is_empty() && parent.split('/').count() >= MAX_FOLDER_DEPTH {
        return parent.to_string();
    }
    if parent.is_empty() {
        segment(name)
    } else {
        format!("{parent}/{}", segment(name))
    }
}

/// qutebrowser's `bookmarks/urls`: `url title` per line, all at the top level.
pub fn parse_qutebrowser(text: &str) -> Imported {
    let mut out = Imported::default();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (url, title) = match line.split_once(char::is_whitespace) {
            Some((u, t)) => (u, t.trim()),
            None => (line, ""),
        };
        out.bookmarks.push(Bookmark {
            url: url.to_string(),
            title: title.to_string(),
            folder: String::new(),
            added: String::new(),
            key: String::new(),
        });
    }
    out
}

/// Chrome's `Bookmarks` JSON. The bookmarks bar becomes the top level; the other roots
/// ("Other bookmarks", "Mobile bookmarks") become folders when they hold anything.
pub fn parse_chrome(text: &str) -> Result<Imported, String> {
    let doc: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("not a Chrome bookmarks file: {e}"))?;
    let roots = doc
        .get("roots")
        .and_then(|r| r.as_object())
        .ok_or("not a Chrome bookmarks file: no \"roots\"")?;
    let mut out = Imported::default();
    let mut names: Vec<&String> = roots.keys().collect();
    // Chrome's own order first, anything newer after.
    let rank = |k: &str| match k {
        "bookmark_bar" => 0,
        "other" => 1,
        "synced" => 2,
        _ => 3,
    };
    names.sort_by_key(|k| (rank(k), (*k).clone()));
    for key in names {
        let root = &roots[key];
        let Some(children) = root.get("children").and_then(|c| c.as_array()) else {
            continue;
        };
        if children.is_empty() {
            continue;
        }
        let path = if key == "bookmark_bar" {
            String::new()
        } else {
            let name = root.get("name").and_then(|n| n.as_str()).unwrap_or(key);
            let path = join("", name);
            out.folder(&path);
            path
        };
        chrome_children(children, &path, &mut out);
    }
    Ok(out.dedup_folders())
}

fn chrome_children(children: &[serde_json::Value], folder: &str, out: &mut Imported) {
    for node in children {
        let name = node.get("name").and_then(|n| n.as_str()).unwrap_or("");
        match node.get("type").and_then(|t| t.as_str()) {
            Some("url") => {
                let url = node.get("url").and_then(|u| u.as_str()).unwrap_or("");
                if url.is_empty() {
                    continue;
                }
                // Microseconds since 1601-01-01 (Windows FILETIME epoch), as a string.
                let added = node
                    .get("date_added")
                    .and_then(|d| d.as_str())
                    .and_then(|d| d.parse::<i64>().ok())
                    .map(|us| us / 1_000_000 - 11_644_473_600)
                    .filter(|&secs| secs > 0)
                    .map(rfc3339)
                    .unwrap_or_default();
                out.bookmarks.push(Bookmark {
                    url: url.to_string(),
                    title: name.to_string(),
                    folder: folder.to_string(),
                    added,
                    key: String::new(),
                });
            }
            Some("folder") => {
                let path = join(folder, name);
                out.folder(&path);
                if let Some(c) = node.get("children").and_then(|c| c.as_array()) {
                    chrome_children(c, &path, out);
                }
            }
            _ => {}
        }
    }
}

/// The Netscape bookmark HTML every browser exports (`<DT><H3>folder</H3><DL>...</DL>`,
/// `<DT><A HREF=... ADD_DATE=...>title</A>`). The toolbar folder
/// (`PERSONAL_TOOLBAR_FOLDER`) becomes the top level, as Chrome's bookmarks bar does.
pub fn parse_netscape(text: &str) -> Imported {
    let mut out = Imported::default();
    // One entry per open <DL>: the folder its items go to.
    let mut stack: Vec<String> = Vec::new();
    // The <H3> seen last, waiting for its <DL>: (path, is the toolbar).
    let mut pending: Option<String> = None;
    let mut rest = text;
    while let Some(lt) = rest.find('<') {
        rest = &rest[lt + 1..];
        let Some((name, attrs, after)) = read_tag(rest) else {
            break;
        };
        rest = after;
        let current = stack.last().cloned().unwrap_or_default();
        match name.as_str() {
            "h3" => {
                let (title, after) = read_text(rest, "</h3");
                rest = after;
                let toolbar = attr(&attrs, "personal_toolbar_folder")
                    .is_some_and(|v| v.eq_ignore_ascii_case("true"));
                pending = Some(if toolbar && stack.len() <= 1 {
                    current
                } else {
                    let path = join(&current, &title);
                    out.folder(&path);
                    path
                });
            }
            "dl" => stack.push(pending.take().unwrap_or(current)),
            "/dl" => {
                stack.pop();
            }
            "a" => {
                let (title, after) = read_text(rest, "</a");
                rest = after;
                let url = attr(&attrs, "href").unwrap_or_default();
                if url.is_empty() || url.starts_with("place:") {
                    continue;
                }
                let added = attr(&attrs, "add_date")
                    .and_then(|d| d.trim().parse::<i64>().ok())
                    .filter(|&secs| secs > 0)
                    .map(rfc3339)
                    .unwrap_or_default();
                out.bookmarks.push(Bookmark {
                    url,
                    title,
                    folder: current,
                    added,
                    key: String::new(),
                });
            }
            _ => {}
        }
    }
    out.dedup_folders()
}

/// A tag's attributes: lowercased names, entity-decoded values.
type Attrs = Vec<(String, String)>;

/// After a `<`: the lowercased tag name (`/dl` for a closing tag), its attributes and the
/// text after the `>`.
fn read_tag(s: &str) -> Option<(String, Attrs, &str)> {
    let end_name = s
        .find(|c: char| c.is_whitespace() || c == '>')
        .unwrap_or(s.len());
    let name = s[..end_name].to_ascii_lowercase();
    let mut attrs = Vec::new();
    let mut rest = &s[end_name..];
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            return None;
        }
        if let Some(after) = rest.strip_prefix('>') {
            return Some((name, attrs, after));
        }
        if let Some(after) = rest.strip_prefix("/>") {
            return Some((name, attrs, after));
        }
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '=' || c == '>')
            .unwrap_or(rest.len());
        let key = rest[..end].to_ascii_lowercase();
        rest = rest[end..].trim_start();
        let value = if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            let (value, after) = match after.chars().next() {
                Some(q @ ('"' | '\'')) => {
                    let body = &after[1..];
                    let close = body.find(q).unwrap_or(body.len());
                    (&body[..close], body.get(close + 1..).unwrap_or(""))
                }
                _ => {
                    let close = after
                        .find(|c: char| c.is_whitespace() || c == '>')
                        .unwrap_or(after.len());
                    (&after[..close], &after[close..])
                }
            };
            rest = after;
            decode_entities(value)
        } else {
            if key.is_empty() {
                // A stray character: skip it.
                rest = rest.get(1..).unwrap_or("");
                continue;
            }
            String::new()
        };
        attrs.push((key, value));
    }
}

/// The text up to the next tag, decoded, and what follows: past the closing tag `close`
/// (lowercase, without `>`) when that is the next tag. Titles never hold a raw `<`.
fn read_text<'a>(s: &'a str, close: &str) -> (String, &'a str) {
    let end = s.find('<').unwrap_or(s.len());
    let text = decode_entities(s[..end].trim());
    let tail = &s[end..];
    let closes = tail
        .get(..close.len())
        .is_some_and(|t| t.eq_ignore_ascii_case(close));
    let after = if closes {
        tail.find('>').map_or("", |i| &tail[i + 1..])
    } else {
        tail
    };
    (text, after)
}

fn attr(attrs: &[(String, String)], key: &str) -> Option<String> {
    attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}

/// `&amp;`, `&lt;`, `&gt;`, `&quot;`, `&apos;`, `&#39;`, `&#x27;`; unknown ones stay.
fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let semi = rest.find(';').filter(|&i| i <= 10);
        let decoded = semi.and_then(|i| {
            let name = &rest[1..i];
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => '\u{a0}',
                _ => {
                    let code = if let Some(hex) =
                        name.strip_prefix("#x").or_else(|| name.strip_prefix("#X"))
                    {
                        u32::from_str_radix(hex, 16).ok()
                    } else {
                        name.strip_prefix('#').and_then(|d| d.parse().ok())
                    };
                    char::from_u32(code?)?
                }
            };
            Some((c, i))
        });
        match decoded {
            Some((c, i)) => {
                out.push(c);
                rest = &rest[i + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Unix seconds as an RFC 3339 UTC date (`2026-10-28T09:30:00Z`).
pub fn rfc3339(secs: i64) -> String {
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quickmarks_round_trip_and_spaces_in_names() {
        let text = "qute https://qutebrowser.org\nmy site http://example.com/\n\nbroken\n";
        let (q, errors) = Quickmarks::parse(text);
        assert_eq!(errors, vec!["Invalid quickmark 'broken'"]);
        assert_eq!(q.get("qute").unwrap(), "https://qutebrowser.org");
        assert_eq!(q.get("my site").unwrap(), "http://example.com/");
        assert_eq!(q.get_by_url("http://example.com/").unwrap(), "my site");
        assert_eq!(
            q.to_text(),
            "qute https://qutebrowser.org\nmy site http://example.com/\n"
        );
    }

    #[test]
    fn quickmark_overwrite_keeps_position() {
        let (mut q, _) = Quickmarks::parse("a http://a/\nb http://b/\n");
        q.add("a", "http://a2/").unwrap();
        assert_eq!(q.to_text(), "a http://a2/\nb http://b/\n");
        assert_eq!(
            q.add("", "http://x/"),
            Err(Error::Invalid("Can't set mark with empty name!".into()))
        );
        q.delete("a").unwrap();
        assert!(q.delete("a").is_err());
        assert_eq!(
            q.get("a").unwrap_err().to_string(),
            "Quickmark 'a' does not exist!"
        );
        assert_eq!(
            q.get_by_url("http://nope/").unwrap_err().to_string(),
            "Quickmark for 'http://nope/' not found!"
        );
    }

    const NOW: &str = "2026-10-28T09:30:00Z";

    fn urls(b: &Bookmarks) -> Vec<(&str, &str)> {
        b.iter()
            .map(|m| (m.url.as_str(), m.folder.as_str()))
            .collect()
    }

    #[test]
    fn bookmarks_add_toggle_and_qutebrowser_texts() {
        let mut b = Bookmarks::from_qutebrowser("http://a/ Site A\nhttp://b/\n", NOW);
        assert_eq!(b.len(), 2);
        assert_eq!(b.get("http://a/").unwrap().title, "Site A");
        assert_eq!(b.get("http://a/").unwrap().added, NOW);
        assert_eq!(
            b.add("http://c/", "C", "", NOW, false),
            Ok(Added::Added { new_folder: false })
        );
        assert_eq!(
            b.add("http://c/", "C", "", NOW, false),
            Err(Error::AlreadyExists)
        );
        assert_eq!(b.add("http://c/", "C", "", NOW, true), Ok(Added::Removed));
        assert!(!b.contains("http://c/"));
        assert_eq!(
            b.delete("http://c/").unwrap_err().to_string(),
            "Bookmark 'http://c/' not found!"
        );
        assert_eq!(Error::AlreadyExists.to_string(), "Bookmark already exists!");
        assert_eq!(
            b.add("", "x", "", NOW, false).unwrap_err().to_string(),
            "Can't set mark with empty URL!"
        );
    }

    #[test]
    fn add_creates_folder_and_ancestors() {
        let mut b = Bookmarks::default();
        assert_eq!(
            b.add("http://j/", "Jira", " Work//Jira/ ", NOW, false),
            Ok(Added::Added { new_folder: true })
        );
        assert_eq!(b.folders(), ["Work", "Work/Jira"]);
        assert_eq!(b.get("http://j/").unwrap().folder, "Work/Jira");
        assert_eq!(
            b.get("http://j/").unwrap().label(),
            "Work/Jira \u{203a} Jira"
        );
        assert_eq!(
            b.add("http://w/", "Wiki", "Work", NOW, false),
            Ok(Added::Added { new_folder: false })
        );
        assert!(b.folder_exists(""));
        assert_eq!(b.count_in("Work"), 2);
        assert_eq!(b.count_directly_in("Work"), 1);
        let top: Vec<&String> = b.subfolders("").collect();
        assert_eq!(top, ["Work"]);
    }

    #[test]
    fn move_bookmark() {
        let mut b = Bookmarks::default();
        b.add("http://a/", "A", "", NOW, false).unwrap();
        assert_eq!(b.move_to("http://a/", "Reading/Later"), Ok(true));
        assert_eq!(urls(&b), [("http://a/", "Reading/Later")]);
        assert_eq!(b.move_to("http://a/", "/"), Ok(false));
        assert_eq!(urls(&b), [("http://a/", "")]);
        // The folder it left stays (empty folders are kept until deleted).
        assert!(b.folder_exists("Reading/Later"));
        assert_eq!(
            b.move_to("http://nope/", "X").unwrap_err().to_string(),
            "Bookmark 'http://nope/' not found!"
        );
        assert!(!b.folder_exists("X"));
    }

    #[test]
    fn rename_folder_moves_subfolders() {
        let mut b = Bookmarks::default();
        b.add("http://j/", "Jira", "Work/Jira", NOW, false).unwrap();
        b.add("http://d/", "Deep", "Work/Jira/Boards", NOW, false)
            .unwrap();
        b.add("http://w/", "Wiki", "Work", NOW, false).unwrap();
        b.add("http://o/", "Other", "Workshop", NOW, false).unwrap();
        assert_eq!(b.rename_folder("Work", "Job"), Ok(3));
        assert_eq!(
            urls(&b),
            [
                ("http://j/", "Job/Jira"),
                ("http://d/", "Job/Jira/Boards"),
                ("http://w/", "Job"),
                // A name that merely starts the same is not inside the folder.
                ("http://o/", "Workshop"),
            ]
        );
        assert_eq!(
            b.folders(),
            ["Job", "Job/Jira", "Job/Jira/Boards", "Workshop"]
        );
        // Into a new parent: its ancestors are created.
        assert_eq!(b.rename_folder("Job/Jira", "Archive/2026/Jira"), Ok(2));
        assert!(b.folder_exists("Archive") && b.folder_exists("Archive/2026"));
        assert_eq!(
            b.get("http://d/").unwrap().folder,
            "Archive/2026/Jira/Boards"
        );
        assert_eq!(
            b.rename_folder("Nope", "X").unwrap_err().to_string(),
            "Folder 'Nope' not found!"
        );
        assert_eq!(
            b.rename_folder("Job", "Workshop").unwrap_err().to_string(),
            "Folder 'Workshop' already exists!"
        );
        assert_eq!(
            b.rename_folder("Archive", "Archive/Old")
                .unwrap_err()
                .to_string(),
            "Can't move folder 'Archive' into itself!"
        );
        assert!(b.rename_folder("", "X").is_err());
    }

    #[test]
    fn create_empty_folder() {
        let mut b = Bookmarks::default();
        assert_eq!(b.create_folder(" Work / Jira "), Ok(()));
        assert_eq!(b.folders(), ["Work", "Work/Jira"]);
        assert_eq!(b.count_in("Work"), 0);
        assert_eq!(
            b.create_folder("Work").unwrap_err().to_string(),
            "Folder 'Work' already exists!"
        );
        assert!(b.create_folder("/").is_err());
        // An empty folder survives the file.
        let (back, _) = Bookmarks::from_toml(&b.to_toml()).unwrap();
        assert_eq!(back.folders(), ["Work", "Work/Jira"]);
        // Bookmarks file into it like any folder.
        assert_eq!(
            b.add("http://j/", "Jira", "Work/Jira", NOW, false),
            Ok(Added::Added { new_folder: false })
        );
    }

    #[test]
    fn delete_folder_moves_contents_to_parent() {
        let mut b = Bookmarks::default();
        b.add("http://j/", "Jira", "Work/Jira", NOW, false).unwrap();
        b.add("http://d/", "Deep", "Work/Jira/Boards", NOW, false)
            .unwrap();
        b.add("http://x/", "X", "Work/Boards", NOW, false).unwrap();
        assert_eq!(b.delete_folder("Work/Jira"), Ok(2));
        assert_eq!(
            urls(&b),
            [
                ("http://j/", "Work"),
                ("http://d/", "Work/Boards"),
                ("http://x/", "Work/Boards"),
            ]
        );
        // Work/Jira/Boards merged into the existing Work/Boards.
        assert_eq!(b.folders(), ["Work", "Work/Boards"]);
        assert_eq!(b.delete_folder("Work"), Ok(3));
        assert_eq!(b.folders(), ["Boards"]);
        assert_eq!(b.get("http://j/").unwrap().folder, "");
        assert_eq!(
            b.delete_folder("Work").unwrap_err().to_string(),
            "Folder 'Work' not found!"
        );
        // An empty folder goes without moving anything.
        b.add("http://e/", "E", "Empty", NOW, false).unwrap();
        b.move_to("http://e/", "").unwrap();
        assert_eq!(b.count_in("Empty"), 0);
        assert_eq!(b.delete_folder("Empty"), Ok(0));
        assert!(!b.folder_exists("Empty"));
    }

    #[test]
    fn toml_round_trip_keeps_empty_folders_and_order() {
        let mut b = Bookmarks::default();
        b.add("http://z/", "Zed \"quoted\"", "Zeta", NOW, false)
            .unwrap();
        b.add("http://a/", "A", "", "", false).unwrap();
        b.add("http://e/", "E", "Alpha/Empty", NOW, false).unwrap();
        b.move_to("http://e/", "Zeta").unwrap();
        let text = b.to_toml();
        assert!(text.contains("added = 2026-10-28T09:30:00Z\n"), "{text}");
        let (back, warnings) = Bookmarks::from_toml(&text).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(back, b);
        assert_eq!(back.folders(), ["Zeta", "Alpha", "Alpha/Empty"]);
        assert_eq!(back.get("http://z/").unwrap().title, "Zed \"quoted\"");
        assert_eq!(back.get("http://a/").unwrap().added, "");
    }

    #[test]
    fn toml_by_hand() {
        let text = r#"
            [[bookmark]]
            url = "https://jira.example/"
            title = "Jira"
            folder = "Work/Jira"
            added = "2026-01-02T03:04:05Z"
            future_field = 1

            [[bookmark]]
            title = "no url"

            [[bookmark]]
            url = "https://top.example/"
        "#;
        let (b, warnings) = Bookmarks::from_toml(text).unwrap();
        assert_eq!(warnings.len(), 1);
        assert_eq!(b.folders(), ["Work", "Work/Jira"]);
        assert_eq!(
            urls(&b),
            [
                ("https://jira.example/", "Work/Jira"),
                ("https://top.example/", "")
            ]
        );
        assert_eq!(
            b.get("https://jira.example/").unwrap().added,
            "2026-01-02T03:04:05Z"
        );
        assert!(Bookmarks::from_toml("[[bookmark]\nurl=").is_err());
        assert_eq!(Bookmarks::from_toml("").unwrap().0, Bookmarks::default());
    }

    #[test]
    fn keys_round_trip_only_when_set() {
        let mut b = Bookmarks::default();
        b.add("http://a/", "A", "", NOW, false).unwrap();
        b.add("http://b/", "B", "Work", NOW, false).unwrap();
        // Without keys the file is what 1.16 wrote: no `key` line at all.
        assert!(!b.to_toml().contains("key"), "{}", b.to_toml());
        b.set_key("http://a/", "j").unwrap();
        let text = b.to_toml();
        assert!(text.contains("folder = \"\"\nadded = 2026-10-28T09:30:00Z\nkey = \"j\"\n"));
        let (back, warnings) = Bookmarks::from_toml(&text).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(back, b);
        assert_eq!(back.get("http://a/").unwrap().key, "j");
        assert_eq!(back.get("http://b/").unwrap().key, "");
        // Clearing removes the line again.
        b.set_key("http://a/", "").unwrap();
        assert!(!b.to_toml().contains("key"));
    }

    #[test]
    fn key_rules_and_conflicts() {
        let mut b = Bookmarks::default();
        b.add("http://a/", "A", "", NOW, false).unwrap();
        b.add("http://b/", "B", "", NOW, false).unwrap();
        b.add("http://c/", "C", "Work", NOW, false).unwrap();
        b.set_key("http://a/", "jk").unwrap();
        let err = |r: Result<(), Error>| r.unwrap_err().to_string();
        // Unique per folder, and no key may be a prefix of another there.
        assert_eq!(
            err(b.set_key("http://b/", "jk")),
            "Key 'jk' clashes with key 'jk' of \"A\" in the top level"
        );
        assert!(b.set_key("http://b/", "j").is_err());
        assert!(b.set_key("http://b/", "jkl").is_err());
        b.set_key("http://b/", "jl").unwrap();
        // Another folder may reuse it; a bookmark may keep (re-set) its own.
        b.set_key("http://c/", "jk").unwrap();
        b.set_key("http://a/", "jk").unwrap();
        assert!(err(b.set_key("http://a/", "J")).contains("lowercase only"));
        assert!(err(b.set_key("http://a/", "a b")).contains("no spaces"));
        assert!(err(b.set_key("http://a/", "a/b")).contains("starts the filter"));
        assert!(err(b.set_key("http://a/", "abcdefghi")).contains("longer than 8"));
        assert_eq!(
            err(b.set_key("http://nope/", "x")),
            "Bookmark 'http://nope/' not found!"
        );
        // A move into a folder where the key is taken is refused, and changes nothing.
        let e = b.move_to("http://c/", "").unwrap_err().to_string();
        assert!(
            e.starts_with("Can't move it: its key 'jk' clashes with key 'jk' of \"A\""),
            "{e}"
        );
        assert_eq!(b.get("http://c/").unwrap().folder, "Work");
        // Deleting the folder moves C up; its clashing key goes, A keeps its own.
        b.delete_folder("Work").unwrap();
        assert_eq!(b.get("http://c/").unwrap().folder, "");
        assert_eq!(b.get("http://c/").unwrap().key, "");
        assert_eq!(b.get("http://a/").unwrap().key, "jk");
    }

    #[test]
    fn hand_edited_keys_that_clash_or_are_invalid_are_dropped() {
        let text = r#"
            [[bookmark]]
            url = "http://a/"
            key = "j"

            [[bookmark]]
            url = "http://b/"
            key = "jk"

            [[bookmark]]
            url = "http://c/"
            key = "Big"

            [[bookmark]]
            url = "http://d/"
            folder = "Work"
            key = "j"
        "#;
        let (b, warnings) = Bookmarks::from_toml(text).unwrap();
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].contains("http://b/") && warnings[0].contains("clashes with key 'j'"));
        assert!(warnings[1].contains("http://c/") && warnings[1].contains("lowercase"));
        let keys: Vec<&str> = b.iter().map(|m| m.key.as_str()).collect();
        assert_eq!(keys, ["j", "", "", "j"]);
    }

    const CHROME: &str = r#"{
       "checksum": "0", "version": 1,
       "roots": {
          "synced": {"children": [], "name": "Mobile bookmarks", "type": "folder"},
          "other": {"children": [
             {"type": "url", "name": "Loose", "url": "https://loose.example/", "date_added": "0"}
          ], "name": "Other bookmarks", "type": "folder"},
          "bookmark_bar": {"children": [
             {"type": "url", "name": "Bar link", "url": "https://bar.example/",
              "date_added": "13406895000000000"},
             {"type": "folder", "name": "Work", "children": [
                {"type": "folder", "name": "Jira", "children": [
                   {"type": "url", "name": "Board", "url": "https://jira.example/board"}
                ]},
                {"type": "folder", "name": "Empty", "children": []},
                {"type": "folder", "name": "A/B", "children": [
                   {"type": "url", "name": "Slash", "url": "https://slash.example/"}
                ]}
             ]},
             {"type": "url", "name": "Dup", "url": "https://bar.example/"}
          ], "name": "Bookmarks bar", "type": "folder"}
       }
    }"#;

    #[test]
    fn chrome_import() {
        let imported = parse_chrome(CHROME).unwrap();
        assert_eq!(
            imported.folders,
            [
                "Work",
                "Work/Jira",
                "Work/Empty",
                "Work/A-B",
                "Other bookmarks"
            ]
        );
        let got: Vec<(&str, &str, &str)> = imported
            .bookmarks
            .iter()
            .map(|b| (b.url.as_str(), b.folder.as_str(), b.added.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("https://bar.example/", "", "2025-11-06T09:30:00Z"),
                ("https://jira.example/board", "Work/Jira", ""),
                ("https://slash.example/", "Work/A-B", ""),
                ("https://bar.example/", "", ""),
                ("https://loose.example/", "Other bookmarks", ""),
            ]
        );
        let mut b = Bookmarks::default();
        b.add("https://loose.example/", "mine", "", NOW, false)
            .unwrap();
        let report = b.import(imported, NOW);
        assert_eq!(report.imported, 3);
        assert_eq!(report.skipped, 2);
        assert_eq!(
            report.folders,
            [
                (String::new(), 1),
                ("Work/Jira".to_string(), 1),
                ("Work/A-B".to_string(), 1)
            ]
        );
        assert!(b.folder_exists("Work/Empty"));
        assert_eq!(b.get("https://jira.example/board").unwrap().added, NOW);
        assert_eq!(
            report.to_string(),
            "Imported 3 bookmarks into 3 folders (top level 1, Work/Jira 1, Work/A-B 1); \
             skipped 2 already bookmarked"
        );
        assert!(parse_chrome("{}").is_err());
        assert!(parse_chrome("not json").is_err());
    }

    #[test]
    fn netscape_import() {
        let html = r#"<!DOCTYPE NETSCAPE-Bookmark-file-1>
<!-- This is an automatically generated file. -->
<META HTTP-EQUIV="Content-Type" CONTENT="text/html; charset=UTF-8">
<TITLE>Bookmarks</TITLE>
<H1>Bookmarks</H1>
<DL><p>
    <DT><H3 ADD_DATE="1700000000" PERSONAL_TOOLBAR_FOLDER="true">Bookmarks bar</H3>
    <DL><p>
        <DT><A HREF="https://bar.example/?a=1&amp;b=2" ADD_DATE="1700000000" ICON="data:image/png;base64,AAA=">Bar &amp; grill</A>
        <DT><H3>Work</H3>
        <DL><p>
            <DT><h3>Jira</h3>
            <dl><p>
                <DT><a href='https://jira.example/'>Jira &#39;board&#x27;</a>
            </dl><p>
            <DT><H3>Empty</H3>
            <DL><p>
            </DL><p>
        </DL><p>
    </DL><p>
    <DT><A HREF="place:sort=8">Recent</A>
    <DT><A HREF="https://menu.example/">Menu item</A>
    <DD>A description that is not a title
    <DT><H3 UNFILED_BOOKMARKS_FOLDER="true">Other Bookmarks</H3>
    <DL><p>
        <DT><A HREF="https://other.example/">Other</A>
    </DL><p>
</DL><p>
"#;
        let imported = parse_netscape(html);
        assert_eq!(
            imported.folders,
            ["Work", "Work/Jira", "Work/Empty", "Other Bookmarks"]
        );
        let got: Vec<(&str, &str, &str, &str)> = imported
            .bookmarks
            .iter()
            .map(|b| {
                (
                    b.url.as_str(),
                    b.title.as_str(),
                    b.folder.as_str(),
                    b.added.as_str(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                (
                    "https://bar.example/?a=1&b=2",
                    "Bar & grill",
                    "",
                    "2023-11-14T22:13:20Z"
                ),
                ("https://jira.example/", "Jira 'board'", "Work/Jira", ""),
                ("https://menu.example/", "Menu item", "", ""),
                ("https://other.example/", "Other", "Other Bookmarks", ""),
            ]
        );
        assert_eq!(parse_netscape("garbage < no tags"), Imported::default());
    }

    #[test]
    fn qutebrowser_import_and_dates() {
        let imported = parse_qutebrowser("http://a/ A title\n\nhttp://b/\n");
        assert_eq!(imported.bookmarks.len(), 2);
        assert!(imported.bookmarks.iter().all(|b| b.folder.is_empty()));
        assert_eq!(imported.bookmarks[0].title, "A title");
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(rfc3339(1_793_179_800), "2026-10-28T09:30:00Z");
        assert_eq!(normalize_folder("/"), "");
        assert_eq!(parent_folder("A/B/C"), "A/B");
        assert_eq!(parent_folder("A"), "");
    }

    /// Found by a size sweep after the `importers` and `bookmarks` fuzz targets: every
    /// bookmark, folder and quickmark was checked against all the ones before it, so
    /// reading 50,000 of them took seconds (bookmarks.toml at every start, an import, the
    /// quickmarks file). Bulk reads now look them up in a set.
    #[test]
    fn many_bookmarks_load_in_linear_time() {
        let n = 20_000;
        let html: String = (0..n)
            .map(|i| format!("<DT><H3>F{i}</H3>\n<DL><p>\n<DT><A HREF=\"https://e{i}.example/\">B</A>\n</DL><p>\n"))
            .collect();
        let quick: String = (0..n)
            .map(|i| format!("q{i} https://e{i}.example/\n"))
            .collect();
        let start = std::time::Instant::now();
        let imported = parse_netscape(&html);
        assert_eq!(imported.folders.len(), n);
        let mut marks = Bookmarks::default();
        let report = marks.import(imported.clone(), "2026-01-01T00:00:00Z");
        assert_eq!((report.imported, report.new_folders), (n, n));
        assert_eq!(report.folders.len(), n);
        let again = marks.import(imported, "2026-01-01T00:00:00Z");
        assert_eq!((again.imported, again.skipped), (0, n));
        let (back, warnings) = Bookmarks::from_toml(&marks.to_toml()).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(back, marks);
        let (q, errors) = Quickmarks::parse(&quick);
        assert!(errors.is_empty());
        assert_eq!(q.len(), n);
        let took = start.elapsed();
        assert!(took < std::time::Duration::from_secs(2), "{took:?}");
        // Duplicates still go the way they went: the first bookmark, the last quickmark.
        let (b, w) = Bookmarks::from_toml(
            "[[bookmark]]\nurl = \"u\"\ntitle = \"1\"\n[[bookmark]]\nurl = \"u\"\ntitle = \"2\"\n",
        )
        .unwrap();
        assert_eq!(
            (b.len(), b.get("u").unwrap().title.as_str(), w.len()),
            (1, "1", 1)
        );
        let (q, _) = Quickmarks::parse("a https://1/\nb https://2/\na https://3/\n");
        assert_eq!(q.to_text(), "a https://3/\nb https://2/\n");
    }

    /// Found by the `bookmarks` fuzz target: a 4 KB bookmarks.toml with a 500-level
    /// folder path took seconds (every ancestor is stored as a full path, so a path of
    /// d levels costs d squared), and a 100 KB one would not fit in memory. Every folder
    /// path, wherever it comes from, keeps at most `MAX_FOLDER_DEPTH` levels.
    #[test]
    fn folder_paths_are_capped_everywhere() {
        let deep = vec!["F"; 20_000].join("/");
        let kept = vec!["F"; MAX_FOLDER_DEPTH].join("/");
        assert_eq!(normalize_folder(&deep), kept);
        let start = std::time::Instant::now();
        let toml = format!(
            "[[folder]]\npath = \"{deep}\"\n[[bookmark]]\nurl = \"u\"\nfolder = \"{deep}/G\"\n"
        );
        let (mut b, _) = Bookmarks::from_toml(&toml).unwrap();
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
        assert_eq!(b.folders().len(), MAX_FOLDER_DEPTH);
        assert_eq!(b.get("u").unwrap().folder, kept);
        // A rename into a deep folder cannot get past the cap either.
        b.add("v", "", "A/B", "", false).unwrap();
        b.rename_folder("A", &vec!["G"; MAX_FOLDER_DEPTH].join("/"))
            .unwrap();
        let depth = |p: &str| p.split('/').count();
        assert!(b.folders().iter().all(|f| depth(f) <= MAX_FOLDER_DEPTH));
        assert_eq!(depth(&b.get("v").unwrap().folder), MAX_FOLDER_DEPTH);
        let (back, _) = Bookmarks::from_toml(&b.to_toml()).unwrap();
        assert_eq!(back, b);
    }

    /// Found by a size sweep after the `importers` fuzz target: a 1 MB Netscape file
    /// nesting 50,000 folders made paths of every length up to 50,000 segments (gigabytes)
    /// and the import ran out of memory. Deeper folders now merge into the deepest one kept.
    #[test]
    fn deep_folder_nesting_is_capped() {
        let depth = MAX_FOLDER_DEPTH + 500;
        let html = "<DT><H3>F</H3>\n<DL><p>\n".repeat(depth)
            + "<DT><A HREF=\"https://deep.example/\">Deep</A>\n";
        let imported = parse_netscape(&html);
        let segments = |p: &str| p.split('/').count();
        assert_eq!(imported.folders.len(), MAX_FOLDER_DEPTH);
        assert!(
            imported
                .folders
                .iter()
                .all(|f| segments(f) <= MAX_FOLDER_DEPTH)
        );
        assert_eq!(segments(&imported.bookmarks[0].folder), MAX_FOLDER_DEPTH);
        let mut marks = Bookmarks::default();
        let report = marks.import(imported, "2026-01-01T00:00:00Z");
        assert_eq!(report.imported, 1);
        assert_eq!(marks.folders().len(), MAX_FOLDER_DEPTH);
        // A folder name with slashes is one segment, so it cannot get past the cap either.
        assert_eq!(
            join(&vec!["F"; MAX_FOLDER_DEPTH].join("/"), "a/b"),
            vec!["F"; MAX_FOLDER_DEPTH].join("/")
        );
        assert_eq!(join("F", "a/b"), "F/a-b");
    }
}
