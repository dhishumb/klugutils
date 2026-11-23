use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::ZeroizeOnDrop;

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

impl Settings {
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
