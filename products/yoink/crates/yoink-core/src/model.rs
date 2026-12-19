use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::{Zeroize, ZeroizeOnDrop};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Category {
    Login,
    CreditCard,
    SecureNote,
    Custom(String),
}

impl Category {
    pub fn label(&self) -> &str {
        match self {
            Category::Login => "Login",
            Category::CreditCard => "Credit Card",
            Category::SecureNote => "Note",
            Category::Custom(s) => s,
        }
    }

    pub fn all_builtin() -> [Category; 3] {
        [Category::Login, Category::CreditCard, Category::SecureNote]
    }

    /// The machine name (`ls --json`'s `category`, the store's column):
    /// `login`, `card`, `note`, or a custom category's own name.
    pub fn key(&self) -> &str {
        match self {
            Category::Login => "login",
            Category::CreditCard => "card",
            Category::SecureNote => "note",
            Category::Custom(s) => s,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardFields {
    pub holder: Option<String>,
    pub number: Option<String>,
    pub expiry: Option<String>,
    pub cvv: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: Uuid,
    pub category: Category,
    pub title: String,
    pub username: Option<String>,
    pub password: String,
    pub url: Option<String>,
    pub notes: Option<String>,
    pub card: Option<CardFields>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub tags: Vec<String>,
}

/// An entry let go (the TUI locking, a command ending) zeroes its secret
/// fields first, so they do not stay in freed memory.
impl Drop for Entry {
    fn drop(&mut self) {
        self.password.zeroize();
        if let Some(n) = &mut self.notes {
            n.zeroize();
        }
        if let Some(c) = &mut self.card {
            for f in [&mut c.holder, &mut c.number, &mut c.expiry, &mut c.cvv]
                .into_iter()
                .flatten()
            {
                f.zeroize();
            }
        }
    }
}

impl Entry {
    pub fn new(category: Category, title: impl Into<String>) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            category,
            title: title.into(),
            username: None,
            password: String::new(),
            url: None,
            notes: None,
            card: None,
            created_at: now,
            updated_at: now,
            tags: Vec::new(),
        }
    }

    pub fn matches(&self, query: &str) -> bool {
        let q = query.to_lowercase();
        self.title.to_lowercase().contains(&q)
            || self
                .username
                .as_deref()
                .is_some_and(|u| u.to_lowercase().contains(&q))
            || self
                .url
                .as_deref()
                .is_some_and(|u| u.to_lowercase().contains(&q))
            || self.tags.iter().any(|t| t.to_lowercase().contains(&q))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default = "default_idle_lock_secs")]
    pub idle_lock_secs: u64,
    #[serde(default = "default_clipboard_clear_secs")]
    pub clipboard_clear_secs: u64,
    #[serde(default)]
    pub custom_categories: Vec<String>,
}

fn default_idle_lock_secs() -> u64 {
    300
}

fn default_clipboard_clear_secs() -> u64 {
    15
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            idle_lock_secs: default_idle_lock_secs(),
            clipboard_clear_secs: default_clipboard_clear_secs(),
            custom_categories: Vec::new(),
        }
    }
}

/// The longest the TUI stays unlocked while idle and a copy stays on the
/// clipboard, whatever the settings say: a day. Nothing secret is held
/// longer than that.
pub const MAX_HOLD_SECS: u64 = 24 * 60 * 60;
/// The shortest idle lock (a shorter one would lock while typing).
pub const MIN_IDLE_LOCK_SECS: u64 = 30;

impl Settings {
    /// The idle lock in effect: `idle_lock_secs` within 30 s and 24 h.
    pub fn idle_lock_effective_secs(&self) -> u64 {
        self.idle_lock_secs.clamp(MIN_IDLE_LOCK_SECS, MAX_HOLD_SECS)
    }

    /// The clipboard clear in effect: `clipboard_clear_secs` within 1 s and
    /// 24 h.
    pub fn clipboard_clear_effective_secs(&self) -> u64 {
        self.clipboard_clear_secs.clamp(1, MAX_HOLD_SECS)
    }

    /// All categories available for new entries: built-ins plus any user-defined ones.
    pub fn available_categories(&self) -> Vec<Category> {
        let mut v: Vec<Category> = Category::all_builtin().to_vec();
        v.extend(self.custom_categories.iter().cloned().map(Category::Custom));
        v
    }

    /// Returns true if `name` matches a built-in category label, case-insensitive.
    pub fn is_builtin_name(name: &str) -> bool {
        let n = name.trim().to_lowercase();
        matches!(
            n.as_str(),
            "login" | "credit card" | "creditcard" | "note" | "securenote"
        )
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ZeroizeOnDrop)]
pub struct Vault {
    #[zeroize(skip)]
    pub entries: Vec<Entry>,
    #[zeroize(skip)]
    #[serde(default)]
    pub settings: Settings,
}

impl Vault {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, entry: Entry) {
        self.entries.push(entry);
    }

    pub fn remove(&mut self, id: Uuid) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        self.entries.len() != before
    }

    pub fn find(&self, query: &str) -> Vec<&Entry> {
        self.entries.iter().filter(|e| e.matches(query)).collect()
    }

    pub fn get(&self, id: Uuid) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    pub fn get_mut(&mut self, id: Uuid) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|e| e.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_idle_lock_and_the_clipboard_clear_are_held_to_a_day() {
        let mut s = Settings::default();
        let both = |s: &Settings| {
            (
                s.idle_lock_effective_secs(),
                s.clipboard_clear_effective_secs(),
            )
        };
        assert_eq!(both(&s), (300, 15));
        // "Never" (any huge value) is a day: nothing is held longer.
        s.idle_lock_secs = u64::MAX;
        s.clipboard_clear_secs = u64::MAX;
        assert_eq!(both(&s), (MAX_HOLD_SECS, MAX_HOLD_SECS));
        s.idle_lock_secs = MAX_HOLD_SECS + 1;
        s.clipboard_clear_secs = MAX_HOLD_SECS;
        assert_eq!(both(&s), (86_400, 86_400));
        // Too short is raised: 30 s to lock, 1 s to clear.
        s.idle_lock_secs = 0;
        s.clipboard_clear_secs = 0;
        assert_eq!(both(&s), (30, 1));
    }
}
