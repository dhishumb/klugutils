//! Quickmarks and bookmarks, ported from qutebrowser's `browser/urlmarks.py`. Both keep
//! insertion order like the Python dicts they mirror, and both round-trip through
//! qutebrowser's line formats so existing `quickmarks` and `bookmarks/urls` files can be
//! copied over. No I/O here: the shell reads and writes the files.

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
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            match line.rsplit_once(char::is_whitespace) {
                Some((name, url)) if !name.trim().is_empty() => {
                    marks.set(name.trim(), url);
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

/// `url title` per line; the title is optional and may contain spaces.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bookmarks {
    marks: Vec<(String, String)>,
}

impl Bookmarks {
    pub fn parse(text: &str) -> Self {
        let mut marks = Self::default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let (url, title) = match line.split_once(char::is_whitespace) {
                Some((u, t)) => (u, t.trim()),
                None => (line, ""),
            };
            marks.set(url, title);
        }
        marks
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for (url, title) in &self.marks {
            out.push_str(url);
            if !title.is_empty() {
                out.push(' ');
                out.push_str(title);
            }
            out.push('\n');
        }
        out
    }

    /// `(url, title)` in file order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.marks.iter().map(|(u, t)| (u.as_str(), t.as_str()))
    }

    pub fn len(&self) -> usize {
        self.marks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.marks.is_empty()
    }

    pub fn contains(&self, url: &str) -> bool {
        self.marks.iter().any(|(u, _)| u == url)
    }

    fn set(&mut self, url: &str, title: &str) {
        match self.marks.iter_mut().find(|(u, _)| u == url) {
            Some(entry) => entry.1 = title.to_string(),
            None => self.marks.push((url.to_string(), title.to_string())),
        }
    }

    /// Add a bookmark. Returns `Ok(true)` when added; with `toggle`, an existing bookmark is
    /// removed instead and `Ok(false)` returned. Without `toggle` an existing one is an error.
    pub fn add(&mut self, url: &str, title: &str, toggle: bool) -> Result<bool, Error> {
        if url.is_empty() {
            return Err(Error::Invalid("Can't set mark with empty URL!".into()));
        }
        if self.contains(url) {
            if toggle {
                self.delete(url)?;
                return Ok(false);
            }
            return Err(Error::AlreadyExists);
        }
        self.set(url, title);
        Ok(true)
    }

    pub fn delete(&mut self, url: &str) -> Result<(), Error> {
        let before = self.marks.len();
        self.marks.retain(|(u, _)| u != url);
        if self.marks.len() == before {
            Err(Error::DoesNotExist(format!("Bookmark '{url}' not found!")))
        } else {
            Ok(())
        }
    }

    pub fn clear(&mut self) {
        self.marks.clear();
    }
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

    #[test]
    fn bookmarks_round_trip_and_toggle() {
        let mut b = Bookmarks::parse("http://a/ Site A\nhttp://b/\n");
        assert_eq!(b.to_text(), "http://a/ Site A\nhttp://b/\n");
        assert_eq!(b.add("http://c/", "C", false), Ok(true));
        assert_eq!(b.add("http://c/", "C", false), Err(Error::AlreadyExists));
        assert_eq!(b.add("http://c/", "C", true), Ok(false));
        assert!(!b.contains("http://c/"));
        assert_eq!(
            b.delete("http://c/").unwrap_err().to_string(),
            "Bookmark 'http://c/' not found!"
        );
        assert_eq!(Error::AlreadyExists.to_string(), "Bookmark already exists!");
    }
}
