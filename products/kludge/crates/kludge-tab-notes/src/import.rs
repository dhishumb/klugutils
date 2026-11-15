//! `kludge notes import <dir>` and `I` in the Notes list: a folder of
//! markdown (a OneNote export, an Obsidian vault) into notes.
//!
//! Every `.md` / `.markdown` / `.txt` under the folder (hidden entries
//! skipped) becomes a note: the title from front matter, else the first
//! `# ` heading, else the file name; the category from front matter, else
//! (with `category_from_path`) the folder path relative to the root
//! (`a/b/c`); tags / pinned from front matter; images referenced by a
//! relative path stored as attachments (the reference rewritten to
//! `kludge://image/<id>`); `[[links]]` kept as written; created / updated
//! from the file's times. The note remembers its file (`source_path`), so
//! a re-import updates it instead of adding a second copy, and one whose
//! text is unchanged is skipped.

use std::path::{Path, PathBuf};
use std::time::{Instant, UNIX_EPOCH};

use kludge_storage::VectorRow;
use sha2::{Digest, Sha256};

use crate::store::NoteStore;
use crate::{NOTES_TABLE, NotePayload, parse_frontmatter};

/// What an import does.
#[derive(Clone, Debug, Default)]
pub struct ImportOptions {
    /// A note without a front-matter category takes its folder path.
    pub category_from_path: bool,
    /// Plan and report only: nothing is written (no embedding either).
    pub dry_run: bool,
}

/// One file's line in the report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReportLine {
    /// Relative to the import root.
    pub path: String,
    /// The note title (added / updated) or the reason (skipped / warning).
    pub detail: String,
}

/// What an import did (or, dry, would do).
#[derive(Clone, Debug, Default)]
pub struct ImportReport {
    pub root: PathBuf,
    pub dry_run: bool,
    pub added: Vec<ReportLine>,
    pub updated: Vec<ReportLine>,
    pub skipped: Vec<ReportLine>,
    /// Non-fatal problems (an image not found or not decodable).
    pub warnings: Vec<ReportLine>,
    /// Files with other extensions, not looked at.
    pub ignored: usize,
    /// Walking, reading and parsing, in ms.
    pub plan_ms: u128,
    /// Embedding (on the importing thread), in ms.
    pub embed_ms: u128,
    /// Writing the rows, in ms.
    pub write_ms: u128,
}

impl ImportReport {
    /// One line: the counts and the time.
    pub fn summary(&self) -> String {
        let mut s = format!(
            "import {}: {} added, {} updated, {} skipped",
            self.root.display(),
            self.added.len(),
            self.updated.len(),
            self.skipped.len()
        );
        if !self.warnings.is_empty() {
            s.push_str(&format!(", {} warning(s)", self.warnings.len()));
        }
        if self.ignored > 0 {
            s.push_str(&format!(", {} other file(s) ignored", self.ignored));
        }
        s.push_str(&format!(
            " ({} ms; embedding {} ms)",
            self.plan_ms + self.write_ms,
            self.embed_ms
        ));
        if self.dry_run {
            s.push_str(" - dry run, nothing written");
        }
        s
    }

    /// One line per file: `+` added, `~` updated, `-` skipped (with the
    /// reason), `!` a warning.
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        for l in &self.added {
            out.push(format!("+ {} -> {}", l.path, l.detail));
        }
        for l in &self.updated {
            out.push(format!("~ {} -> {}", l.path, l.detail));
        }
        for l in &self.skipped {
            out.push(format!("- {}: {}", l.path, l.detail));
        }
        for l in &self.warnings {
            out.push(format!("! {}: {}", l.path, l.detail));
        }
        out
    }
}

/// Largest text file imported.
const MAX_NOTE_BYTES: u64 = 4 * 1024 * 1024;
/// Rows embedded and written per batch.
const BATCH: usize = 256;

/// The note extensions an import reads.
pub(crate) fn is_note_file(p: &Path) -> bool {
    matches!(
        p.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("md" | "markdown" | "txt")
    )
}

/// Every file under `dir`, hidden entries skipped, sorted.
pub(crate) fn walk_files(dir: &Path, skip_dir: Option<&str>) -> Vec<PathBuf> {
    fn go(dir: &Path, skip: Option<&str>, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') || Some(name.as_ref()) == skip {
                continue;
            }
            match e.file_type() {
                Ok(t) if t.is_dir() => go(&e.path(), skip, out),
                Ok(t) if t.is_file() => out.push(e.path()),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    go(dir, skip_dir, &mut out);
    out.sort();
    out
}

/// A file's mtime and created time, in unix seconds.
pub(crate) fn file_times(meta: &std::fs::Metadata) -> (i64, i64) {
    let secs = |t: std::io::Result<std::time::SystemTime>| {
        t.ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
    };
    let modified = secs(meta.modified()).unwrap_or_else(crate::now_secs);
    let created = secs(meta.created()).unwrap_or(modified).min(modified);
    (created, modified)
}

/// A note parsed from a file's text: title, body, tags, pinned and the
/// front matter's category (`Some(None)` = explicitly none).
pub(crate) struct ParsedFile {
    pub id: Option<String>,
    pub title: String,
    pub body: String,
    pub tags: Vec<String>,
    pub pinned: bool,
    pub category: Option<Option<String>>,
}

/// Parse a note file. `.txt` is all body (title = the file name);
/// markdown takes front matter, then the first `# ` heading as the title
/// (dropped from the body when it is the first line of text).
pub(crate) fn parse_file(text: &str, path: &Path) -> ParsedFile {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "untitled".into());
    // A UTF-8 byte-order mark (EF BB BF) some exporters write.
    let text = match text.as_bytes() {
        [0xef, 0xbb, 0xbf, ..] => &text[3..],
        _ => text,
    };
    let text = text.replace("\r\n", "\n");
    let is_txt = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("txt"));
    if is_txt {
        return ParsedFile {
            id: None,
            title: stem,
            body: text,
            tags: Vec::new(),
            pinned: false,
            category: None,
        };
    }
    let (fm, rest) = parse_frontmatter(&text);
    let mut body = rest;
    let mut heading = None;
    let first = body
        .lines()
        .enumerate()
        .find(|(_, l)| !l.trim().is_empty())
        .map(|(i, l)| (i, l.to_string()));
    // The first line of text as the title when it is a `# ` heading - and,
    // under a front-matter title, only when it repeats it (a vault file's
    // body may open with a heading of its own).
    if let Some((i, line)) = first
        && let Some(h) = line.trim_start().strip_prefix("# ")
        && fm
            .title
            .as_deref()
            .is_none_or(|t| t.trim().eq_ignore_ascii_case(h.trim()))
    {
        heading = Some(h.trim().to_string());
        let mut lines: Vec<&str> = body.lines().collect();
        lines.drain(..=i);
        while lines.first().is_some_and(|l| l.trim().is_empty()) {
            lines.remove(0);
        }
        let had_nl = body.ends_with('\n');
        body = lines.join("\n");
        if had_nl && !body.is_empty() {
            body.push('\n');
        }
    }
    let title = fm
        .title
        .clone()
        .filter(|t| !t.trim().is_empty())
        .or(heading)
        .unwrap_or(stem);
    ParsedFile {
        id: fm.id.clone(),
        title,
        body,
        tags: {
            // `generated: true` (a hub note's file) keeps its tag.
            let mut tags = fm.tags.clone().unwrap_or_default();
            if fm.generated == Some(true)
                && !tags
                    .iter()
                    .any(|t| t.eq_ignore_ascii_case(crate::hubs::GENERATED_TAG))
            {
                tags.push(crate::hubs::GENERATED_TAG.to_string());
            }
            tags
        },
        pinned: fm.pinned.unwrap_or(false),
        category: fm.category,
    }
}

/// The deterministic id of the note imported from `source`.
fn import_id(source: &str) -> String {
    let digest = Sha256::digest(format!("import:{source}").as_bytes());
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// `%20`-style escapes decoded (image paths in exports are URL-encoded).
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && s.is_char_boundary(i + 3)
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

/// Rewrite every `![alt](relative/path)` in `body` whose file exists
/// next to `dir` into `![alt](kludge://image/<id>)`, storing the bytes
/// (unless `dry`). Returns the attachments and the warnings.
fn import_images(
    store: &NoteStore,
    body: &mut String,
    dir: &Path,
    dry: bool,
) -> (Vec<crate::NoteAttachment>, Vec<String>) {
    let mut atts: Vec<crate::NoteAttachment> = Vec::new();
    let mut warnings = Vec::new();
    let mut out = String::with_capacity(body.len());
    let mut rest = body.as_str();
    while let Some(open) = rest.find("![") {
        out.push_str(&rest[..open]);
        let tail = &rest[open..];
        let parsed = tail[2..].find("](").and_then(|alt_end| {
            let alt = &tail[2..2 + alt_end];
            let after = &tail[2 + alt_end + 2..];
            let close = after.find(')')?;
            Some((alt, &after[..close], 2 + alt_end + 2 + close + 1))
        });
        let Some((alt, target, len)) = parsed else {
            out.push_str("![");
            rest = &tail[2..];
            continue;
        };
        let raw = target.trim();
        // `path "title"` and `<path>` forms.
        let raw = raw.split(" \"").next().unwrap_or(raw).trim();
        let raw = raw.trim_start_matches('<').trim_end_matches('>');
        let remote = raw.contains("://")
            || raw.starts_with("data:")
            || raw.starts_with('#')
            || raw.is_empty();
        if remote {
            out.push_str(&tail[..len]);
        } else {
            let p = dir.join(percent_decode(raw));
            let label = if alt.is_empty() {
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            } else {
                alt.to_string()
            };
            match std::fs::read(&p) {
                Ok(bytes) => match store.put_image(&bytes, &label, !dry) {
                    Ok(att) => {
                        out.push_str(&format!("![{alt}](kludge://image/{})", att.id));
                        if !atts.iter().any(|a| a.id == att.id) {
                            atts.push(att);
                        }
                    }
                    Err(e) => {
                        warnings.push(format!("image {raw}: {e}"));
                        out.push_str(&tail[..len]);
                    }
                },
                Err(_) => {
                    warnings.push(format!("image {raw} not found"));
                    out.push_str(&tail[..len]);
                }
            }
        }
        rest = &tail[len..];
    }
    out.push_str(rest);
    *body = out;
    (atts, warnings)
}

/// Import every note file under `dir` into `store`.
pub fn import_dir(
    store: &NoteStore,
    dir: &Path,
    opts: &ImportOptions,
) -> Result<ImportReport, String> {
    let started = Instant::now();
    if !dir.is_dir() {
        return Err(format!("{} is not a folder", dir.display()));
    }
    let root = dir
        .canonicalize()
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut report = ImportReport {
        root: root.clone(),
        dry_run: opts.dry_run,
        ..Default::default()
    };
    let existing = store.list();
    let by_source: std::collections::HashMap<&str, (&String, &NotePayload)> = existing
        .iter()
        .filter_map(|(id, p)| Some((p.source_path.as_deref()?, (id, p))))
        .collect();
    let mut writes: Vec<(String, NotePayload)> = Vec::new();
    for path in walk_files(&root, None) {
        let rel = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if !is_note_file(&path) {
            report.ignored += 1;
            continue;
        }
        let skip = |report: &mut ImportReport, why: String| {
            report.skipped.push(ReportLine {
                path: rel.clone(),
                detail: why,
            })
        };
        let meta = match std::fs::metadata(&path) {
            Ok(m) => m,
            Err(e) => {
                skip(&mut report, format!("unreadable: {e}"));
                continue;
            }
        };
        if meta.len() > MAX_NOTE_BYTES {
            skip(
                &mut report,
                format!("too large ({} KB, the cap is 4 MB)", meta.len() / 1024),
            );
            continue;
        }
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                skip(&mut report, format!("unreadable: {e}"));
                continue;
            }
        };
        let Ok(text) = String::from_utf8(bytes) else {
            skip(&mut report, "not UTF-8 text".into());
            continue;
        };
        if text.trim().is_empty() {
            skip(&mut report, "empty file".into());
            continue;
        }
        let parsed = parse_file(&text, &path);
        let folder = Path::new(&rel)
            .parent()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .filter(|p| !p.is_empty());
        let category = match parsed.category {
            Some(c) => c,
            None if opts.category_from_path => folder,
            None => None,
        };
        let mut body = parsed.body;
        let file_dir = path.parent().unwrap_or(&root);
        let (attachments, warns) = import_images(store, &mut body, file_dir, opts.dry_run);
        for w in warns {
            report.warnings.push(ReportLine {
                path: rel.clone(),
                detail: w,
            });
        }
        let (created, modified) = file_times(&meta);
        let source = path.to_string_lossy().into_owned();
        let shown = match &category {
            Some(c) => format!("{} [{c}]", parsed.title),
            None => parsed.title.clone(),
        };
        let line = ReportLine {
            path: rel.clone(),
            detail: shown,
        };
        match by_source.get(source.as_str()) {
            Some((id, old)) => {
                let same = old.title == parsed.title
                    && old.body_md == body
                    && old.tags == parsed.tags
                    && old.category == category;
                if same {
                    skip(&mut report, "unchanged".into());
                    continue;
                }
                let mut p = (*old).clone();
                p.title = parsed.title;
                p.body_md = body;
                p.tags = parsed.tags;
                p.category = category;
                p.pinned = p.pinned || parsed.pinned;
                for a in attachments {
                    if !p.attachments.iter().any(|x| x.id == a.id) {
                        p.attachments.push(a);
                    }
                }
                p.updated_at = modified.max(old.updated_at + 1);
                report.updated.push(line);
                writes.push(((*id).clone(), p));
            }
            None => {
                let p = NotePayload {
                    title: parsed.title,
                    body_md: body,
                    tags: parsed.tags,
                    pinned: parsed.pinned,
                    attachments,
                    category,
                    created_at: created,
                    updated_at: modified,
                    source_path: Some(source.clone()),
                    conflict: false,
                };
                report.added.push(line);
                writes.push((import_id(&source), p));
            }
        }
    }
    report.plan_ms = started.elapsed().as_millis();
    if opts.dry_run || writes.is_empty() {
        return Ok(report);
    }
    for chunk in writes.chunks(BATCH) {
        let t = Instant::now();
        let mut rows = Vec::with_capacity(chunk.len());
        for (id, p) in chunk {
            rows.push(VectorRow {
                id: id.clone(),
                embedding: store.embed(p)?,
                payload: serde_json::to_value(p).map_err(|e| format!("serialize: {e}"))?,
            });
        }
        report.embed_ms += t.elapsed().as_millis();
        let t = Instant::now();
        store
            .vec
            .upsert(NOTES_TABLE, &rows)
            .map_err(|e| format!("write: {e}"))?;
        if let Some(r) = rows.first() {
            store.record_written(r.embedding.len());
        }
        report.write_ms += t.elapsed().as_millis();
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{MemKv, MemVec, store_over};
    use std::sync::Arc;

    fn png() -> Vec<u8> {
        let img = image::RgbImage::from_pixel(3, 2, image::Rgb([200, 10, 10]));
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    fn fixture(tag: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("kludge-notes-import-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("Work/Projects/res")).unwrap();
        std::fs::create_dir_all(d.join(".obsidian")).unwrap();
        std::fs::write(
            d.join("Work/Projects/Plan.md"),
            "---\ntags: [q4, roadmap]\n---\n# The plan\n\nSee [[Ideas]] and [[src/lib.rs#main]].\n\n![chart](res/chart%20one.png)\n![gone](res/missing.png)\n",
        )
        .unwrap();
        std::fs::write(d.join("Work/Projects/res/chart one.png"), png()).unwrap();
        std::fs::write(d.join("Ideas.md"), "No heading here.\n[[The plan]]\n").unwrap();
        std::fs::write(
            d.join("Work/fm.md"),
            "---\ntitle: Front title\ncategory: personal\npinned: true\n---\nbody\n",
        )
        .unwrap();
        std::fs::write(d.join("Work/log.txt"), "# not a heading\nplain text\n").unwrap();
        std::fs::write(d.join("Work/empty.md"), "  \n").unwrap();
        std::fs::write(d.join("Work/photo.jpg"), b"x").unwrap();
        std::fs::write(d.join(".obsidian/app.md"), "hidden").unwrap();
        d
    }

    /// Plan test 1: nested folders, front matter, images, links, a `.txt`;
    /// re-import updates (never duplicates); `--dry-run` writes nothing;
    /// the report.
    #[test]
    fn import_a_fixture_folder() {
        let dir = fixture("main");
        let kv = Arc::new(MemKv::default());
        let vec = Arc::new(MemVec::default());
        let (store, _rt) = store_over(kv.clone(), vec.clone());
        let opts = ImportOptions {
            category_from_path: true,
            dry_run: true,
        };
        let dry = import_dir(&store, &dir, &opts).unwrap();
        assert_eq!(dry.added.len(), 4, "{:?}", dry.lines());
        assert!(vec.rows().is_empty(), "a dry run writes nothing");
        assert!(kv.is_empty(crate::IMAGES_TABLE), "not even the images");
        assert!(
            dry.summary().ends_with("dry run, nothing written"),
            "{}",
            dry.summary()
        );

        let opts = ImportOptions {
            category_from_path: true,
            dry_run: false,
        };
        let rep = import_dir(&store, &dir, &opts).unwrap();
        assert_eq!(rep.added.len(), 4, "{:?}", rep.lines());
        assert_eq!(
            rep.skipped,
            vec![ReportLine {
                path: "Work/empty.md".into(),
                detail: "empty file".into()
            }]
        );
        assert_eq!(rep.ignored, 2, "the png and the jpg");
        assert_eq!(rep.warnings.len(), 1);
        assert_eq!(rep.warnings[0].detail, "image res/missing.png not found");
        let lines = rep.lines();
        assert!(
            lines.contains(&"+ Work/Projects/Plan.md -> The plan [Work/Projects]".to_string()),
            "{lines:?}"
        );
        assert!(
            lines.contains(&"- Work/empty.md: empty file".to_string()),
            "{lines:?}"
        );
        assert!(
            rep.summary().starts_with(&format!(
                "import {}: 4 added, 0 updated, 1 skipped, 1 warning(s), 2 other file(s) ignored",
                rep.root.display()
            )),
            "{}",
            rep.summary()
        );

        let notes = store.list();
        let by = |t: &str| {
            notes
                .iter()
                .find(|(_, p)| p.title == t)
                .map(|(_, p)| p.clone())
                .unwrap_or_else(|| panic!("{t}: {notes:?}"))
        };
        let plan = by("The plan");
        assert_eq!(plan.category.as_deref(), Some("Work/Projects"));
        assert_eq!(plan.tags, vec!["q4", "roadmap"]);
        assert!(
            plan.body_md
                .starts_with("See [[Ideas]] and [[src/lib.rs#main]]."),
            "{}",
            plan.body_md
        );
        assert_eq!(plan.attachments.len(), 1);
        let att = &plan.attachments[0];
        assert_eq!((att.width, att.height, att.alt.as_str()), (3, 2, "chart"));
        assert!(
            plan.body_md
                .contains(&format!("![chart](kludge://image/{})", att.id))
        );
        assert!(
            plan.body_md.contains("![gone](res/missing.png)"),
            "a missing image stays as written"
        );
        assert!(!kv.is_empty(crate::IMAGES_TABLE));
        let ideas = by("Ideas");
        assert_eq!(ideas.category, None, "top level: no category");
        assert_eq!(ideas.body_md, "No heading here.\n[[The plan]]\n");
        let fm = by("Front title");
        assert_eq!(
            fm.category.as_deref(),
            Some("personal"),
            "front matter wins over the path"
        );
        assert!(fm.pinned);
        let txt = by("log");
        assert_eq!(
            txt.body_md, "# not a heading\nplain text\n",
            "a .txt is all body"
        );
        assert!(
            plan.source_path
                .as_deref()
                .unwrap()
                .ends_with("Work/Projects/Plan.md")
        );
        assert!(plan.updated_at > 0 && plan.created_at <= plan.updated_at);

        // Re-import: unchanged files skip, an edited one updates in place.
        let again = import_dir(&store, &dir, &opts).unwrap();
        assert_eq!(
            (again.added.len(), again.updated.len()),
            (0, 0),
            "{:?}",
            again.lines()
        );
        assert!(
            again
                .skipped
                .iter()
                .filter(|l| l.detail == "unchanged")
                .count()
                == 4
        );
        std::fs::write(dir.join("Ideas.md"), "Changed.\n").unwrap();
        let third = import_dir(&store, &dir, &opts).unwrap();
        assert_eq!(third.updated.len(), 1, "{:?}", third.lines());
        assert_eq!(third.lines()[0], "~ Ideas.md -> Ideas");
        assert_eq!(store.list().len(), 4, "never a duplicate");
        assert_eq!(by_title(&store, "Ideas").body_md, "Changed.\n");

        // Without --category-from-path the folders don't make categories.
        let (store2, _rt2) = store_over(Arc::new(MemKv::default()), Arc::new(MemVec::default()));
        import_dir(&store2, &dir, &ImportOptions::default()).unwrap();
        assert_eq!(by_title(&store2, "The plan").category, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn by_title(store: &NoteStore, t: &str) -> NotePayload {
        store
            .list()
            .into_iter()
            .find(|(_, p)| p.title == t)
            .unwrap()
            .1
    }

    #[test]
    fn percent_escapes_decode() {
        assert_eq!(percent_decode("a%20b.png"), "a b.png");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
    }

    /// The measurement: 1,000 notes imported (embedding, on this thread,
    /// reported apart). `cargo test -p kludge-tab-notes import_1000 --
    /// --ignored --nocapture`.
    #[test]
    #[ignore]
    fn import_1000_notes_timing() {
        let d = std::env::temp_dir().join(format!("kludge-notes-1000-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for i in 0..1000 {
            let sub = d.join(format!("section{}/page{}", i % 10, i % 7));
            std::fs::create_dir_all(&sub).unwrap();
            std::fs::write(
                sub.join(format!("note{i}.md")),
                format!(
                    "---\ntags: [t{}]\n---\n# Note {i}\n\nBody of note {i}, see [[Note {}]].\n{}\n",
                    i % 5,
                    (i + 1) % 1000,
                    "lorem ipsum ".repeat(40)
                ),
            )
            .unwrap();
        }
        let db_dir =
            std::env::temp_dir().join(format!("kludge-notes-1000-db-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&db_dir);
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let store = Arc::new(kludge_storage::SqliteStore::open(db_dir.join("kludge.db")).unwrap());
        let embedder = Arc::new(kludge_agents::embeddings::EmbeddingClient::with_fake_model(
            std::time::Duration::ZERO,
            std::time::Duration::ZERO,
        ));
        let ns = NoteStore::new(store.clone(), store.clone(), embedder, rt.handle().clone());
        let t = Instant::now();
        let rep = import_dir(
            &ns,
            &d,
            &ImportOptions {
                category_from_path: true,
                dry_run: false,
            },
        )
        .unwrap();
        let total = t.elapsed();
        println!("{}", rep.summary());
        println!(
            "1000 notes: total {:?}, without embedding {} ms (plan {} + write {}), embedding {} ms",
            total,
            rep.plan_ms + rep.write_ms,
            rep.plan_ms,
            rep.write_ms,
            rep.embed_ms
        );
        assert_eq!(rep.added.len(), 1000);
        let t = Instant::now();
        let again = import_dir(
            &ns,
            &d,
            &ImportOptions {
                category_from_path: true,
                dry_run: false,
            },
        )
        .unwrap();
        println!(
            "re-import (all unchanged): {:?}, {}",
            t.elapsed(),
            again.summary()
        );
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&db_dir);
    }
}
