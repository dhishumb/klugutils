//! Repo hub notes (K2): one generated `repo: <name>` note per indexed
//! root, from the code index's `kg/repos` row ([`kludge_kg::RepoHub`]).
//! Category `repos`, tags `repo:<name>` and `generated`. The body is
//! rewritten by every index run down to its `## Notes` heading; from
//! there on it is the user's and kept verbatim. A hub that is gone (the
//! root un-indexed or the index cleared) leaves its note alone.
//!
//! Called by kludge-core after an index run (the server's `KgIndex`
//! handler, `!index`, the upgrade pass, the git watch) and by the Notes
//! tab itself (on its first build, `R`, after a decision note is saved).
//! Embeds through the [`NoteStore`] (`block_on`): never from inside a
//! tokio task.

use std::collections::{BTreeSet, HashMap};

use kludge_kg::RepoHub;
use sha2::{Digest, Sha256};

use crate::store::NoteStore;
use crate::templates::DECISION_TAG;
use crate::{NotePayload, now_secs};

/// The category hub notes live in.
pub const HUBS_CATEGORY: &str = "repos";
/// The tag every generated note carries.
pub const GENERATED_TAG: &str = "generated";
/// The heading the user's own part starts at.
const NOTES_HEADING: &str = "## Notes";

/// The note id of `root`'s hub (stable across runs: from the root).
pub fn hub_id(root: &str) -> String {
    let d = Sha256::digest(root.as_bytes());
    let hex: String = d.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("hub-{hex}")
}

/// The hub note's title.
pub fn hub_title(name: &str) -> String {
    format!("repo: {name}")
}

/// Whether `tags` mark a generated hub note (`generated` + `repo:<x>`).
pub(crate) fn is_hub(tags: &[String]) -> bool {
    tags.iter().any(|t| t.eq_ignore_ascii_case(GENERATED_TAG))
        && tags.iter().any(|t| t.to_lowercase().starts_with("repo:"))
}

/// The note's own section: everything from the `## Notes` heading on, or
/// an empty one.
fn user_section(body: &str) -> String {
    let mut at = 0usize;
    for line in body.split_inclusive('\n') {
        if line.trim_end() == NOTES_HEADING {
            return body[at..].to_string();
        }
        at += line.len();
    }
    format!("{NOTES_HEADING}\n\n")
}

/// The titles of the decision notes made in repo `name` (tags `decision`
/// and `repo:<name>`), newest first.
fn decisions_for(notes: &[(String, NotePayload)], name: &str) -> Vec<String> {
    let repo_tag = format!("repo:{name}");
    let mut found: Vec<&NotePayload> = notes
        .iter()
        .map(|(_, p)| p)
        .filter(|p| {
            p.tags.iter().any(|t| t.eq_ignore_ascii_case(DECISION_TAG))
                && p.tags.iter().any(|t| t.eq_ignore_ascii_case(&repo_tag))
        })
        .collect();
    found.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.title.cmp(&b.title)));
    found.into_iter().map(|p| p.title.clone()).collect()
}

/// The generated part of `hub`'s body (everything above `## Notes`).
/// `packages` maps a lowercased manifest package name to its repo's name.
fn generated_part(
    hub: &RepoHub,
    packages: &HashMap<String, String>,
    decisions: &[String],
) -> String {
    let mut o = String::new();
    let when = crate::vault::iso_utc(hub.indexed_at);
    o.push_str(&format!(
        "Generated from the code index: `{}` ({} symbols, {} chunks, indexed {when}). \
         Everything above `{NOTES_HEADING}` is rewritten by the next index run; \
         write yours under it.\n\n",
        hub.root, hub.symbols, hub.chunks
    ));
    if let Some(p) = hub.package.as_deref().filter(|p| !p.is_empty()) {
        o.push_str(&format!("Package: `{p}`\n\n"));
    }
    let none = "- (none)\n";
    o.push_str("## Languages\n");
    if hub.languages.is_empty() {
        o.push_str(none);
    }
    for (lang, files, lines) in &hub.languages {
        o.push_str(&format!("- {lang}: {files} files, {lines} lines\n"));
    }
    o.push_str("\n## Layout\n");
    if hub.layout.is_empty() {
        o.push_str(none);
    }
    for l in &hub.layout {
        o.push_str(&format!("- {}\n", l.trim_end()));
    }
    o.push_str("\n## Entry points\n");
    if hub.entry_points.is_empty() {
        o.push_str(none);
    }
    for (path, label) in &hub.entry_points {
        o.push_str(&format!("- `{path}` - {label}\n"));
    }
    o.push_str("\n## Dependencies\n");
    let mut on: BTreeSet<String> = BTreeSet::new();
    for d in &hub.deps {
        if let Some(repo) = packages.get(&d.name.to_lowercase())
            && *repo != hub.name
        {
            on.insert(repo.clone());
        }
    }
    if !on.is_empty() {
        let links: Vec<String> = on.iter().map(|r| format!("[[{}]]", hub_title(r))).collect();
        o.push_str(&format!("depends on: {}\n\n", links.join(", ")));
    }
    if hub.deps.is_empty() {
        o.push_str(none);
    }
    for d in &hub.deps {
        let ver = d
            .version
            .as_deref()
            .map(|v| format!(" {v}"))
            .unwrap_or_default();
        let kind = if d.kind.is_empty() {
            "runtime"
        } else {
            &d.kind
        };
        o.push_str(&format!("- {}{ver} ({kind}, {})\n", d.name, d.manifest));
    }
    o.push_str("\n## Decisions\n");
    if decisions.is_empty() {
        o.push_str(none);
    }
    for t in decisions {
        o.push_str(&format!("- [[{t}]]\n"));
    }
    o.push('\n');
    o
}

/// Write (or refresh) the hub note of each of `hubs`; returns how many
/// notes were written. A note whose text would not change is left alone
/// (no re-embed).
pub fn materialise(store: &NoteStore, hubs: &[RepoHub]) -> usize {
    if hubs.is_empty() {
        return 0;
    }
    let notes = store.list();
    let packages: HashMap<String, String> = hubs
        .iter()
        .filter_map(|h| {
            let p = h.package.as_deref().filter(|p| !p.is_empty())?;
            Some((p.to_lowercase(), h.name.clone()))
        })
        .collect();
    let now = now_secs();
    let mut writes: Vec<(String, NotePayload)> = Vec::new();
    for hub in hubs {
        let id = hub_id(&hub.root);
        let existing = notes.iter().find(|(i, _)| *i == id).map(|(_, p)| p);
        let user = existing.map_or_else(|| user_section(""), |p| user_section(&p.body_md));
        let decisions = decisions_for(&notes, &hub.name);
        let body = format!("{}{user}", generated_part(hub, &packages, &decisions));
        let title = hub_title(&hub.name);
        let mut tags: Vec<String> = existing.map(|p| p.tags.clone()).unwrap_or_default();
        for t in [format!("repo:{}", hub.name), GENERATED_TAG.to_string()] {
            if !tags.iter().any(|x| x.eq_ignore_ascii_case(&t)) {
                tags.push(t);
            }
        }
        if let Some(p) = existing
            && p.body_md == body
            && p.title == title
            && p.tags == tags
        {
            continue;
        }
        writes.push((
            id,
            NotePayload {
                title,
                body_md: body,
                tags,
                pinned: existing.is_some_and(|p| p.pinned),
                attachments: existing.map(|p| p.attachments.clone()).unwrap_or_default(),
                category: Some(HUBS_CATEGORY.to_string()),
                created_at: existing.map_or(now, |p| p.created_at),
                updated_at: now.max(hub.indexed_at),
                source_path: None,
                conflict: false,
            },
        ));
    }
    let n = writes.len();
    match store.upsert_many(&writes) {
        Ok(()) => n,
        Err(_) => 0,
    }
}

/// Whether some hub in `hubs` is newer than its note (or has none) - the
/// tab's cheap check before [`materialise`].
pub(crate) fn any_stale(store: &NoteStore, hubs: &[RepoHub]) -> bool {
    let notes = store.list();
    hubs.iter().any(|h| {
        let id = hub_id(&h.root);
        notes
            .iter()
            .find(|(i, _)| *i == id)
            .is_none_or(|(_, p)| h.indexed_at > p.updated_at)
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::test_support::{MemKv, MemVec, store_over};
    use kludge_kg::Dep;

    fn hub(name: &str, package: &str, deps: &[&str], at: i64) -> RepoHub {
        RepoHub {
            name: name.into(),
            root: format!("/src/{name}"),
            package: Some(package.into()),
            languages: vec![("python".into(), 12, 3400)],
            layout: vec!["app/ (10 files)".into(), "tests/ (2 files)".into()],
            entry_points: vec![("app/main.py".into(), "app = FastAPI(".into())],
            deps: deps
                .iter()
                .map(|d| Dep {
                    name: (*d).into(),
                    version: Some("1.0".into()),
                    kind: "runtime".into(),
                    manifest: "pyproject.toml".into(),
                })
                .collect(),
            symbols: 40,
            chunks: 55,
            indexed_at: at,
        }
    }

    fn note(store: &NoteStore, id: &str) -> NotePayload {
        store
            .list()
            .into_iter()
            .find(|(i, _)| i == id)
            .map(|(_, p)| p)
            .expect("note")
    }

    /// Plan section 3 (Notes): materialise twice -> one note, the
    /// `## Notes` section kept, the decisions listed; `depends on` links
    /// the indexed repo the manifest names.
    #[test]
    fn materialise_twice_keeps_the_users_section() {
        let (store, _rt) = store_over(Arc::new(MemKv::default()), Arc::new(MemVec::default()));
        let hubs = vec![
            hub("api", "api-svc", &["fastapi", "web-lib"], 100),
            hub("web", "web-lib", &[], 100),
        ];
        assert_eq!(materialise(&store, &hubs), 2);
        let id = hub_id("/src/api");
        let p = note(&store, &id);
        assert_eq!(p.title, "repo: api");
        assert_eq!(p.category.as_deref(), Some("repos"));
        assert!(p.tags.contains(&"repo:api".to_string()) && p.tags.contains(&"generated".into()));
        assert!(
            p.body_md
                .contains("## Languages\n- python: 12 files, 3400 lines\n")
        );
        assert!(
            p.body_md
                .contains("## Entry points\n- `app/main.py` - app = FastAPI(\n")
        );
        assert!(
            p.body_md.contains("depends on: [[repo: web]]\n"),
            "{}",
            p.body_md
        );
        assert!(p.body_md.ends_with("## Notes\n\n"));
        assert!(p.body_md.is_ascii());
        // Unchanged: nothing written.
        assert_eq!(materialise(&store, &hubs), 0);

        // The user writes under ## Notes, and a decision note appears.
        let mut edited = p.clone();
        edited.body_md = format!("{}keep me\n- and me\n", edited.body_md);
        store.upsert(&id, &edited).unwrap();
        let mut d = edited.clone();
        d.title = "Decision: use FastAPI".into();
        d.tags = vec!["decision".into(), "repo:api".into()];
        d.category = Some("decisions".into());
        d.updated_at = 50;
        store.upsert("dec1", &d).unwrap();
        assert_eq!(materialise(&store, &hubs), 1);
        let p = note(&store, &id);
        assert!(
            p.body_md.ends_with("## Notes\n\nkeep me\n- and me\n"),
            "{}",
            p.body_md
        );
        assert!(
            p.body_md
                .contains("## Decisions\n- [[Decision: use FastAPI]]\n")
        );
        // Still one hub note per repo.
        let hubs_n = store
            .list()
            .into_iter()
            .filter(|(_, p)| is_hub(&p.tags))
            .count();
        assert_eq!(hubs_n, 2);
        // A hub that is gone leaves its note.
        assert_eq!(materialise(&store, &hubs[1..]), 0);
        assert!(store.list().iter().any(|(i, _)| *i == id));
        assert!(!any_stale(&store, &hubs));
        let mut newer = hubs.clone();
        newer[0].indexed_at = now_secs() + 100;
        assert!(any_stale(&store, &newer));
    }

    /// A vault round trip keeps `generated: true` (and the tag).
    #[test]
    fn the_vault_file_says_generated() {
        let (store, _rt) = store_over(Arc::new(MemKv::default()), Arc::new(MemVec::default()));
        materialise(&store, &[hub("api", "api", &[], 100)]);
        let id = hub_id("/src/api");
        let p = note(&store, &id);
        let file = crate::vault::render_file(&id, &p);
        assert!(file.contains("\ngenerated: true\n"), "{file}");
        let back = crate::import::parse_file(&file, std::path::Path::new("repos/repo-api.md"));
        assert!(is_hub(&back.tags), "{:?}", back.tags);
        assert_eq!(back.body, p.body_md);
        // An edited file that lost the tag but kept the flag keeps both.
        let edited = file.replace("tags: [repo:api, generated]", "tags: [repo:api]");
        assert_ne!(edited, file);
        let back = crate::import::parse_file(&edited, std::path::Path::new("x.md"));
        assert!(is_hub(&back.tags), "{:?}", back.tags);
        let again = NotePayload {
            tags: back.tags,
            ..p.clone()
        };
        assert!(crate::vault::render_file(&id, &again).contains("generated: true"));
        // A plain note's file says nothing of it.
        let plain = NotePayload {
            tags: vec!["x".into()],
            ..p
        };
        assert!(!crate::vault::render_file("n", &plain).contains("generated"));
    }
}
