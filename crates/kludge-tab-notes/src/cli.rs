//! Read-only peeks at the notes for `kl notes ls / show / search / daily /
//! links` (`docs/plans/cli-quick-access.md` section 7; kludge-core's
//! `notes_cmd` prints them). Pure over the store's tables: nothing here
//! writes, embeds or needs a runtime - the one embedding (`search
//! --related`) is the caller's, which hands the vector to [`related`].
//!
//! The rules are the tab's: the list order is newest first, a title
//! argument matches exactly, then as an id, then case-insensitively, then
//! as a unique prefix ([`find_note`]); backlinks are the tab's
//! (`features::build_backlink_lines`); today's daily note is the one
//! `<leader> d` opens (`Daily/YYYY-MM-DD`, from the template titled
//! `daily` when there is none yet).

use chrono::{Local, TimeZone};
use kludge_storage::{KvStore, VectorStore};
use serde::Serialize;

use crate::{NOTES_TABLE, NotePayload, features, templates};

/// One note as the CLI shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NoteRecord {
    pub id: String,
    pub title: String,
    /// Empty when the note has none.
    pub category: String,
    pub tags: Vec<String>,
    pub pinned: bool,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds.
    pub updated_at: i64,
    /// The stored markdown (without the `# Title` line the editor shows).
    pub body_md: String,
}

impl NoteRecord {
    fn from_payload(id: String, p: NotePayload) -> Self {
        Self {
            id,
            title: p.title,
            category: p.category.unwrap_or_default(),
            tags: p.tags,
            pinned: p.pinned,
            created_at: p.created_at,
            updated_at: p.updated_at,
            body_md: p.body_md,
        }
    }

    /// The note's markdown as one document: `# Title`, then the body (the
    /// title line only when the body does not start with it already).
    pub fn document(&self) -> String {
        document(&self.title, &self.body_md)
    }
}

/// `# title`, a blank line, then `body` - or `body` alone when its first
/// non-blank line is that heading already.
pub fn document(title: &str, body: &str) -> String {
    let first = body.lines().find(|l| !l.trim().is_empty());
    if first.is_some_and(|l| l.trim() == format!("# {title}")) {
        body.to_string()
    } else {
        format!("# {title}\n\n{body}")
    }
}

/// Every live note, newest first (`updated_at`, then the title).
pub fn all_notes(vec: &dyn VectorStore) -> Vec<NoteRecord> {
    let mut out: Vec<NoteRecord> = crate::store::list_payloads(vec)
        .into_iter()
        .map(|(id, p)| NoteRecord::from_payload(id, p))
        .collect();
    out.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.title.cmp(&b.title))
    });
    out
}

/// Whether `category` is `want` or under it (`work` takes `work/x`),
/// case-insensitively.
pub fn in_category(category: &str, want: &str) -> bool {
    let w = want.trim().trim_matches('/').to_lowercase();
    let c = category.trim().trim_matches('/').to_lowercase();
    c == w || c.starts_with(&format!("{w}/"))
}

/// What a title argument named.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TitleMatch {
    /// The index of the one note.
    One(usize),
    /// Several notes answer: their indices, by title.
    Ambiguous(Vec<usize>),
    NotFound,
}

/// The note `arg` names in `notes`: the exact title, else an exact id,
/// else the title case-insensitively, else a unique case-insensitive
/// prefix of a title. Two notes at the first level that answers are
/// [`TitleMatch::Ambiguous`].
pub fn find_note(notes: &[NoteRecord], arg: &str) -> TitleMatch {
    let arg = arg.trim();
    if arg.is_empty() {
        return TitleMatch::NotFound;
    }
    let lower = arg.to_lowercase();
    let levels: [&dyn Fn(&NoteRecord) -> bool; 4] = [
        &|n| n.title == arg,
        &|n| n.id == arg,
        &|n| n.title.to_lowercase() == lower,
        &|n| n.title.to_lowercase().starts_with(&lower),
    ];
    for hit in levels {
        let mut found: Vec<usize> = (0..notes.len()).filter(|&i| hit(&notes[i])).collect();
        match found.len() {
            0 => continue,
            1 => return TitleMatch::One(found[0]),
            _ => {
                found.sort_by(|&a, &b| notes[a].title.cmp(&notes[b].title));
                return TitleMatch::Ambiguous(found);
            }
        }
    }
    TitleMatch::NotFound
}

/// One full-text hit.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TextMatch {
    pub id: String,
    pub title: String,
    pub category: String,
    /// The matched words in `[ ]`, on one line.
    pub snippet: String,
}

/// Up to `limit` notes matching every word of `query` (`fts_notes`, best
/// first); over a store without a text index, a substring match on the
/// title and the body, newest first.
pub fn search(
    kv: &dyn KvStore,
    notes: &[NoteRecord],
    query: &str,
    limit: usize,
) -> Result<Vec<TextMatch>, String> {
    let by_id = |id: &str| notes.iter().find(|n| n.id == id);
    let one_line = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let Some(ts) = kv.text_search() else {
        let q = query.to_lowercase();
        return Ok(notes
            .iter()
            .filter(|n| {
                n.title.to_lowercase().contains(&q) || n.body_md.to_lowercase().contains(&q)
            })
            .take(limit)
            .map(|n| TextMatch {
                id: n.id.clone(),
                title: n.title.clone(),
                category: n.category.clone(),
                snippet: String::new(),
            })
            .collect());
    };
    let hits = ts.search(NOTES_TABLE, query, limit)?;
    Ok(hits
        .into_iter()
        .filter_map(|h| {
            let n = by_id(&h.id)?;
            Some(TextMatch {
                id: n.id.clone(),
                title: n.title.clone(),
                category: n.category.clone(),
                snippet: one_line(&h.snippet),
            })
        })
        .collect())
}

/// One vector-search hit.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RelatedMatch {
    pub id: String,
    pub title: String,
    pub category: String,
    /// Cosine similarity, `1 - distance`.
    pub score: f32,
}

/// The `limit` notes nearest `embedding` (the query, embedded by the
/// caller with the notes' model).
pub fn related(
    vec: &dyn VectorStore,
    embedding: &[f32],
    limit: usize,
) -> Result<Vec<RelatedMatch>, String> {
    let hits = vec.search(NOTES_TABLE, embedding, limit)?;
    Ok(hits
        .into_iter()
        .filter_map(|h| {
            let p: NotePayload = serde_json::from_value(h.payload).ok()?;
            Some(RelatedMatch {
                id: h.id,
                title: p.title,
                category: p.category.unwrap_or_default(),
                score: 1.0 - h.distance,
            })
        })
        .collect())
}

/// Today's daily note, as `<leader> d` would open it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DailyNote {
    /// `YYYY-MM-DD`.
    pub title: String,
    /// The note exists (`id` is set).
    pub exists: bool,
    pub id: Option<String>,
    /// No note yet: the text is the `daily` template's, expanded.
    pub from_template: bool,
    /// The note's markdown, or the template's.
    pub body_md: String,
}

/// The daily note for the local day of `now_secs` (unix seconds):
/// `Daily/<date>` when it exists, else the template titled `daily` in the
/// `templates` category expanded for it, else `None`.
pub fn daily(notes: &[NoteRecord], templates_category: &str, now_secs: i64) -> Option<DailyNote> {
    let now = Local.timestamp_opt(now_secs, 0).single()?;
    let title = templates::daily_title(&now);
    if let Some(n) = notes
        .iter()
        .find(|n| n.title == title && n.category.eq_ignore_ascii_case(templates::DAILY_CATEGORY))
    {
        return Some(DailyNote {
            title,
            exists: true,
            id: Some(n.id.clone()),
            from_template: false,
            body_md: n.body_md.clone(),
        });
    }
    let tpl = notes.iter().find(|n| {
        n.title.eq_ignore_ascii_case(templates::DAILY_TEMPLATE)
            && templates::is_template(
                Some(n.category.as_str()).filter(|c| !c.is_empty()),
                templates_category,
            )
    })?;
    Some(DailyNote {
        body_md: templates::expand(&tpl.body_md, &title, &now),
        title,
        exists: false,
        id: None,
        from_template: true,
    })
}

/// `YYYY-MM-DD HH:MM` in local time for unix seconds.
pub fn local_time(secs: i64) -> String {
    Local
        .timestamp_opt(secs, 0)
        .single()
        .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

/// One line of another note that links this one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BacklinkLine {
    pub source_id: String,
    pub source_title: String,
    /// 1-based, in the source's body.
    pub line: usize,
    pub text: String,
}

/// Every line of another note linking `target` (`[[Title]]`, with an
/// anchor or alias too), by source title then line - the tab's Links
/// section (`features::build_backlink_lines`).
pub fn backlinks(notes: &[NoteRecord], target: &NoteRecord) -> Vec<BacklinkLine> {
    let payloads: Vec<(String, NotePayload)> = notes
        .iter()
        .map(|n| {
            (
                n.id.clone(),
                NotePayload {
                    title: n.title.clone(),
                    body_md: n.body_md.clone(),
                    tags: Vec::new(),
                    pinned: false,
                    attachments: Vec::new(),
                    category: None,
                    created_at: 0,
                    updated_at: 0,
                    source_path: None,
                    conflict: false,
                },
            )
        })
        .collect();
    let mut table = features::build_backlink_lines(payloads.iter().map(|(i, p)| (i, p)));
    table
        .remove(&target.title.to_lowercase())
        .unwrap_or_default()
        .into_iter()
        .filter(|b| b.source_id != target.id)
        .map(|b| BacklinkLine {
            source_id: b.source_id,
            source_title: b.source_title,
            line: b.line,
            text: b.text,
        })
        .collect()
}

/// One code link a note makes (`[[repo:path#symbol]]`, `notes/code_links`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CodeLinkLine {
    /// As the link wrote it (empty: none).
    pub repo: String,
    pub path: String,
    /// Empty for a file link.
    pub symbol: String,
    /// 1-based, in the note's body.
    pub line: u32,
}

impl CodeLinkLine {
    /// `repo:path#symbol` as the link reads.
    pub fn target(&self) -> String {
        let mut s = String::new();
        if !self.repo.is_empty() {
            s.push_str(&self.repo);
            s.push(':');
        }
        s.push_str(&self.path);
        if !self.symbol.is_empty() {
            s.push('#');
            s.push_str(&self.symbol);
        }
        s
    }
}

/// The code links note `id` makes, by line (`notes/code_links`, which the
/// tab rebuilds on every save).
pub fn code_links_of(kv: &dyn KvStore, id: &str) -> Vec<CodeLinkLine> {
    let rows = kludge_tab_api::code_links::rows_from(
        kv.iter_prefix(kludge_tab_api::code_links::TABLE, b"")
            .unwrap_or_default(),
    );
    let mut out: Vec<CodeLinkLine> = rows
        .into_iter()
        .flat_map(|r| {
            r.refs
                .iter()
                .filter(|x| x.id == id)
                .map(|x| CodeLinkLine {
                    repo: r.repo.clone(),
                    path: r.path.clone(),
                    symbol: r.symbol.clone(),
                    line: x.line,
                })
                .collect::<Vec<_>>()
        })
        .collect();
    out.sort_by(|a, b| (a.line, a.target()).cmp(&(b.line, b.target())));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(id: &str, title: &str, updated: i64) -> NoteRecord {
        NoteRecord {
            id: id.into(),
            title: title.into(),
            category: String::new(),
            tags: Vec::new(),
            pinned: false,
            created_at: 0,
            updated_at: updated,
            body_md: String::new(),
        }
    }

    #[test]
    fn a_title_matches_exactly_then_by_id_case_and_prefix() {
        let notes = vec![
            rec("a1", "Meeting notes", 1),
            rec("b2", "Meeting agenda", 2),
            rec("c3", "meeting notes", 3),
            rec("d4", "Sourdough", 4),
        ];
        assert_eq!(find_note(&notes, "Meeting notes"), TitleMatch::One(0));
        assert_eq!(find_note(&notes, "d4"), TitleMatch::One(3));
        assert_eq!(find_note(&notes, "SOURDOUGH"), TitleMatch::One(3));
        assert_eq!(find_note(&notes, "sour"), TitleMatch::One(3));
        assert_eq!(
            find_note(&notes, "MEETING NOTES"),
            TitleMatch::Ambiguous(vec![0, 2])
        );
        assert_eq!(
            find_note(&notes, "Mee"),
            TitleMatch::Ambiguous(vec![1, 0, 2])
        );
        assert_eq!(find_note(&notes, "zzz"), TitleMatch::NotFound);
        assert_eq!(find_note(&notes, " "), TitleMatch::NotFound);
    }

    #[test]
    fn categories_and_the_document() {
        assert!(in_category("work/projects", "Work"));
        assert!(in_category("work", "work/"));
        assert!(!in_category("workshop", "work"));
        let mut n = rec("a", "T", 0);
        n.body_md = "body".into();
        assert_eq!(n.document(), "# T\n\nbody");
        n.body_md = "\n# T\nbody".into();
        assert_eq!(n.document(), "\n# T\nbody");
    }
}
