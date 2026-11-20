//! Import entries from other password managers.
//!
//! Currently supports the CSV layout that Google Password Manager
//! (passwords.google.com → Settings → Export) and the Chromium family
//! (Chrome, Edge, Brave: `chrome://password-manager/settings` → Export)
//! all write:
//!
//! ```text
//! name,url,username,password,note
//! github.com,https://github.com/login,vikram,hunter2,
//! ```
//!
//! Older Chrome builds omit the `note` column. Column order is not
//! assumed — headers are matched by name, case-insensitively — so a
//! file with the columns shuffled or renamed to common aliases
//! (`title`, `website`, `login`, `notes`, …) still parses.
//!
//! This module is pure: it takes bytes in and hands back `Entry`s plus
//! a report. The frontend decides how to prompt, save, and clean up the
//! plaintext source file.

use crate::{
    Error, Result,
    model::{Category, Entry, Vault},
};
use zeroize::Zeroize;

/// One row of a password CSV, before it becomes an [`Entry`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedRow {
    pub title: String,
    pub url: Option<String>,
    pub username: Option<String>,
    pub password: String,
    pub notes: Option<String>,
}

impl Drop for ImportedRow {
    fn drop(&mut self) {
        self.password.zeroize();
    }
}

/// Column roles we know how to map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Col {
    Title,
    Url,
    Username,
    Password,
    Notes,
}

fn classify_header(h: &str) -> Option<Col> {
    let h = h.trim().trim_start_matches('\u{feff}').to_ascii_lowercase();
    match h.as_str() {
        "name" | "title" | "account" | "site name" => Some(Col::Title),
        "url" | "website" | "web site" | "login_uri" | "uri" | "hostname" => Some(Col::Url),
        "username" | "user" | "login" | "login_username" | "user name" | "email" => {
            Some(Col::Username)
        }
        "password" | "login_password" | "pass" => Some(Col::Password),
        "note" | "notes" | "extra" | "comment" | "comments" => Some(Col::Notes),
        _ => None,
    }
}

/// Parse a Google / Chromium password CSV into rows.
///
/// Errors if the header row has no recognisable `password` column, or if
/// the CSV is malformed. Rows with an empty password **and** empty
/// username are dropped silently (Chrome writes these for passkeys and
/// "never saved" sites); the caller gets a count via [`ImportReport`].
pub fn parse_google_csv(bytes: &[u8]) -> Result<(Vec<ImportedRow>, usize)> {
    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(true)
        .flexible(true)
        .trim(csv::Trim::Headers)
        .from_reader(bytes);

    let headers = rdr
        .headers()
        .map_err(|e| Error::Msg(format!("csv: {e}")))?
        .clone();
    let mapping: Vec<Option<Col>> = headers.iter().map(classify_header).collect();
    if !mapping.contains(&Some(Col::Password)) {
        return Err(Error::Msg(format!(
            "no `password` column found. header was: {}",
            headers.iter().collect::<Vec<_>>().join(",")
        )));
    }

    let mut rows = Vec::new();
    let mut skipped_empty = 0usize;
    for (i, rec) in rdr.records().enumerate() {
        let rec = rec.map_err(|e| Error::Msg(format!("csv row {}: {e}", i + 2)))?;
        let mut row = ImportedRow {
            title: String::new(),
            url: None,
            username: None,
            password: String::new(),
            notes: None,
        };
        for (col, raw) in mapping.iter().zip(rec.iter()) {
            match col {
                Some(Col::Title) => row.title = raw.trim().to_string(),
                Some(Col::Url) => row.url = non_empty(raw.trim()),
                Some(Col::Username) => row.username = non_empty(raw.trim()),
                // Passwords are taken verbatim — leading/trailing
                // whitespace can be significant.
                Some(Col::Password) => row.password = raw.to_string(),
                Some(Col::Notes) => row.notes = non_empty(raw.trim_end()),
                None => {}
            }
        }
        if row.password.is_empty() && row.username.is_none() {
            skipped_empty += 1;
            continue;
        }
        if row.title.is_empty() {
            row.title = row
                .url
                .as_deref()
                .and_then(host_of)
                .unwrap_or_else(|| "untitled".to_string());
        }
        rows.push(row);
    }
    Ok((rows, skipped_empty))
}

fn non_empty(s: &str) -> Option<String> {
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

/// `https://accounts.google.com/signin?x=1` → `accounts.google.com`
fn host_of(url: &str) -> Option<String> {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit('@').next()?; // strip userinfo
    let host = host.split(':').next()?; // strip port
    non_empty(host).map(|h| h.to_ascii_lowercase())
}

/// Normalised URL for duplicate comparison: lowercase, scheme stripped,
/// trailing slash stripped.
fn norm_url(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url);
    rest.trim_end_matches('/').to_ascii_lowercase()
}

/// Two credentials are "the same" when the username and password match
/// and they point at the same place (same URL, or — if either side has
/// no URL — the same title).
fn same_credential(
    a_title: &str,
    a_url: Option<&str>,
    a_user: Option<&str>,
    a_pw: &str,
    b: &Entry,
) -> bool {
    if a_pw != b.password {
        return false;
    }
    let user_eq = match (a_user, b.username.as_deref()) {
        (Some(x), Some(y)) => x.eq_ignore_ascii_case(y),
        (None, None) => true,
        _ => false,
    };
    if !user_eq {
        return false;
    }
    match (a_url, b.url.as_deref()) {
        (Some(x), Some(y)) => norm_url(x) == norm_url(y),
        _ => a_title.eq_ignore_ascii_case(&b.title),
    }
}

/// What an import would do, computed without touching the vault.
#[derive(Debug, Default)]
pub struct ImportReport {
    /// Entries ready to be added to the vault.
    pub new_entries: Vec<Entry>,
    /// Rows that exactly matched an existing entry (or an earlier row
    /// in the same file) and were not turned into entries.
    pub duplicates: Vec<String>,
    /// Rows with neither a password nor a username.
    pub skipped_empty: usize,
}

/// Options for [`plan`].
#[derive(Debug, Clone, Default)]
pub struct ImportOptions {
    /// Tag to attach to every imported entry (e.g. `"google"`).
    pub tag: Option<String>,
    /// Import rows even when an identical credential already exists.
    pub allow_duplicates: bool,
}

/// Turn parsed rows into entries, de-duplicating against `vault` and
/// against earlier rows in the same batch.
pub fn plan(
    vault: &Vault,
    rows: Vec<ImportedRow>,
    skipped_empty: usize,
    opts: &ImportOptions,
) -> ImportReport {
    let mut report = ImportReport {
        skipped_empty,
        ..Default::default()
    };
    for row in rows {
        let is_dup = !opts.allow_duplicates
            && vault
                .entries
                .iter()
                .chain(report.new_entries.iter())
                .any(|e| {
                    same_credential(
                        &row.title,
                        row.url.as_deref(),
                        row.username.as_deref(),
                        &row.password,
                        e,
                    )
                });
        if is_dup {
            report.duplicates.push(describe(&row));
            continue;
        }
        let mut e = Entry::new(Category::Login, row.title.clone());
        e.url = row.url.clone();
        e.username = row.username.clone();
        e.password = row.password.clone();
        e.notes = row.notes.clone();
        if let Some(t) = &opts.tag {
            e.tags.push(t.clone());
        }
        report.new_entries.push(e);
    }
    report
}

/// `title (username)` for human-readable reports. Never includes the password.
pub fn describe(row: &ImportedRow) -> String {
    match &row.username {
        Some(u) => format!("{} ({u})", row.title),
        None => row.title.clone(),
    }
}

/// One-shot convenience: parse + plan.
pub fn plan_google_csv(vault: &Vault, bytes: &[u8], opts: &ImportOptions) -> Result<ImportReport> {
    let (rows, skipped_empty) = parse_google_csv(bytes)?;
    Ok(plan(vault, rows, skipped_empty, opts))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "name,url,username,password,note\n\
github.com,https://github.com/login,vikram,hunter2,\n\
\"Bank, The\",https://bank.example/,vikram@example.com,\"p,w\"\"x\",\"two\nlines\"\n\
passkey.example,https://passkey.example/,,,\n\
,https://noname.example:8443/path,user,pw3,\n";

    #[test]
    fn parses_google_layout() {
        let (rows, empty) = parse_google_csv(SAMPLE.as_bytes()).unwrap();
        assert_eq!(empty, 1, "passkey row has no username or password");
        assert_eq!(rows.len(), 3);

        assert_eq!(rows[0].title, "github.com");
        assert_eq!(rows[0].url.as_deref(), Some("https://github.com/login"));
        assert_eq!(rows[0].username.as_deref(), Some("vikram"));
        assert_eq!(rows[0].password, "hunter2");
        assert_eq!(rows[0].notes, None);

        // quoted comma, escaped quote, multi-line note
        assert_eq!(rows[1].title, "Bank, The");
        assert_eq!(rows[1].password, "p,w\"x");
        assert_eq!(rows[1].notes.as_deref(), Some("two\nlines"));

        // blank name → derived from host, port stripped
        assert_eq!(rows[2].title, "noname.example");
    }

    #[test]
    fn parses_old_chrome_layout_without_note_column() {
        let csv = "name,url,username,password\nx,https://x.example,u,p\n";
        let (rows, _) = parse_google_csv(csv.as_bytes()).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].notes, None);
    }

    #[test]
    fn header_matching_is_case_and_order_insensitive() {
        let csv = "Password,Username,URL,Name\np,u,https://x.example,X\n";
        let (rows, _) = parse_google_csv(csv.as_bytes()).unwrap();
        assert_eq!(rows[0].title, "X");
        assert_eq!(rows[0].password, "p");
    }

    #[test]
    fn utf8_bom_is_tolerated() {
        let csv = "\u{feff}name,url,username,password,note\nx,,u,p,\n";
        let (rows, _) = parse_google_csv(csv.as_bytes()).unwrap();
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn password_whitespace_is_preserved() {
        let csv = "name,url,username,password\nx,,u, p \n";
        let (rows, _) = parse_google_csv(csv.as_bytes()).unwrap();
        assert_eq!(rows[0].password, " p ");
    }

    #[test]
    fn missing_password_column_is_an_error() {
        let csv = "name,url,username\nx,,u\n";
        let err = parse_google_csv(csv.as_bytes()).unwrap_err();
        assert!(err.to_string().contains("password"), "{err}");
    }

    #[test]
    fn plan_dedupes_against_vault_and_within_batch() {
        let mut vault = Vault::new();
        let mut existing = Entry::new(Category::Login, "GitHub");
        existing.url = Some("https://github.com/login/".into());
        existing.username = Some("Vikram".into());
        existing.password = "hunter2".into();
        vault.add(existing);

        let csv = "name,url,username,password,note\n\
github.com,https://github.com/login,vikram,hunter2,\n\
github.com,https://github.com/login,vikram,DIFFERENT,\n\
other,https://other.example,a,b,\n\
other,https://other.example,a,b,\n";
        let report = plan_google_csv(&vault, csv.as_bytes(), &ImportOptions::default()).unwrap();
        assert_eq!(report.new_entries.len(), 2);
        assert_eq!(report.duplicates.len(), 2);
        assert_eq!(report.new_entries[0].password, "DIFFERENT");
        assert_eq!(report.new_entries[1].title, "other");
    }

    #[test]
    fn plan_tags_and_allows_duplicates_on_request() {
        let mut vault = Vault::new();
        let mut existing = Entry::new(Category::Login, "x");
        existing.username = Some("u".into());
        existing.password = "p".into();
        vault.add(existing);

        let csv = "name,url,username,password\nx,,u,p\n";
        let opts = ImportOptions {
            tag: Some("google".into()),
            allow_duplicates: true,
        };
        let report = plan_google_csv(&vault, csv.as_bytes(), &opts).unwrap();
        assert_eq!(report.new_entries.len(), 1);
        assert_eq!(report.new_entries[0].tags, vec!["google"]);
        assert_eq!(report.new_entries[0].category, Category::Login);
    }

    #[test]
    fn describe_never_leaks_password() {
        let row = ImportedRow {
            title: "t".into(),
            url: None,
            username: Some("u".into()),
            password: "SECRET".into(),
            notes: None,
        };
        assert_eq!(describe(&row), "t (u)");
    }
}
