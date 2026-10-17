//! One note from outside the tab: `kludge notes add` (directly, or
//! through the server's `ClientMsg::NotesAdd` so its resident model
//! embeds) - a title, an optional template (`decision`, the built-in one
//! unless the templates category holds the user's own; or any template
//! note by title), code links, tags, a category, a body.

use crate::store::NoteStore;
use crate::templates::{self, DECISION_TITLE};
use crate::{NotePayload, new_note_id, now_secs};

/// What `kludge notes add` asks for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewNote {
    pub title: String,
    /// A template's title (`decision`, or a note in `[notes] templates`).
    pub template: Option<String>,
    /// Code links, as written inside `[[ ]]`: `repo:path#symbol`.
    pub links: Vec<String>,
    pub tags: Vec<String>,
    /// `None`: `[notes] decisions_category` for a decision, else none.
    pub category: Option<String>,
    /// The body; with a template it replaces the template's text (the
    /// links still go under `## Links` when the body has none).
    pub body: Option<String>,
}

/// The repos the links name (`kludge:src/a.rs#f` -> `kludge`), in order.
fn link_repos(links: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in links {
        if let Some(r) = crate::links::parse_link(l).repo
            && !out.contains(&r)
        {
            out.push(r);
        }
    }
    out
}

/// The note `req` describes, as it would be saved (no id yet). `cfg` is
/// `[notes]` (the templates category, the decisions category).
pub(crate) fn compose(
    store: &NoteStore,
    req: &NewNote,
    cfg: &kludge_config::NotesConfig,
) -> Result<NotePayload, String> {
    let title = req.title.trim();
    if title.is_empty() {
        return Err("a note needs a --title".into());
    }
    let now = chrono::Local::now();
    let links = req.links.clone();
    let tpl_name = req
        .template
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());
    let decision = tpl_name.is_some_and(|t| t.eq_ignore_ascii_case(DECISION_TITLE));
    // A template note of that title in the templates category (the
    // user's own decision template wins over the built-in).
    let user_tpl = tpl_name.and_then(|name| {
        store.list().into_iter().find(|(_, p)| {
            p.title.eq_ignore_ascii_case(name)
                && templates::is_template(p.category.as_deref(), &cfg.templates)
        })
    });
    let (tpl_body, tpl_tags) = match (&user_tpl, tpl_name) {
        (Some((_, p)), _) => (Some(p.body_md.clone()), p.tags.clone()),
        (None, Some(_)) if decision => (Some(templates::DECISION_TEMPLATE.to_string()), Vec::new()),
        (None, Some(name)) => {
            return Err(format!(
                "no template `{name}` (a note titled so in the `{}` category)",
                cfg.templates
            ));
        }
        (None, None) => (None, Vec::new()),
    };
    let link_lines: Vec<String> = links.iter().map(|l| format!("- [[{l}]]")).collect();
    let body = match (&req.body, tpl_body) {
        (Some(b), _) => {
            let mut b = b.trim_end().to_string();
            let missing: Vec<&String> = links
                .iter()
                .filter(|l| !b.contains(&format!("[[{l}]]")))
                .collect();
            if !missing.is_empty() {
                b.push_str("\n\n## Links\n");
                for l in missing {
                    b.push_str(&format!("- [[{l}]]\n"));
                }
            } else {
                b.push('\n');
            }
            b
        }
        (None, Some(t)) => {
            let text = templates::expand_with_links(&t, title, &links, &now);
            // The template's own `# Title` line is the title, not body.
            let (_, rest) = crate::split_title_and_body(&text);
            if text.trim_start().starts_with("# ") {
                rest
            } else {
                text
            }
        }
        (None, None) if !link_lines.is_empty() => format!("{}\n", link_lines.join("\n")),
        (None, None) => String::new(),
    };
    let mut tags: Vec<String> = tpl_tags;
    for t in &req.tags {
        if !tags.iter().any(|x| x.eq_ignore_ascii_case(t)) {
            tags.push(t.clone());
        }
    }
    if decision {
        let repos = link_repos(&links);
        tags = templates::decision_tags(&tags, repos.first().map_or("", String::as_str));
        for r in repos.iter().skip(1) {
            let t = format!("repo:{r}");
            if !tags.contains(&t) {
                tags.push(t);
            }
        }
    }
    let category = match &req.category {
        Some(c) if !c.trim().is_empty() => Some(c.trim().trim_matches('/').to_string()),
        Some(_) => None,
        None if decision => Some(cfg.decisions_category.clone()).filter(|c| !c.is_empty()),
        None => None,
    };
    let ts = now_secs();
    Ok(NotePayload {
        title: title.to_string(),
        body_md: body,
        tags,
        pinned: false,
        attachments: Vec::new(),
        category,
        created_at: ts,
        updated_at: ts,
        source_path: None,
        conflict: false,
    })
}

/// Make the note, embed and save it, and rebuild `notes/code_links`;
/// returns its id. Blocks on the embedder: call from a thread, never a
/// tokio task.
pub fn add_note(
    store: &NoteStore,
    req: &NewNote,
    cfg: &kludge_config::NotesConfig,
) -> Result<String, String> {
    let p = compose(store, req, cfg)?;
    let id = new_note_id(&p.title, p.created_at);
    store.upsert(&id, &p)?;
    let notes = store.list();
    crate::code_links::rebuild(store.kv.as_ref(), notes.iter().map(|(i, p)| (i, p)));
    Ok(id)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::test_support::{MemKv, MemVec, store_over};

    /// Plan section 5: `kludge notes add --template decision --link ..`
    /// fills the built-in template, tags it and files it; the code link
    /// lands in `notes/code_links`.
    #[test]
    fn a_decision_note_from_the_cli() {
        let kv = Arc::new(MemKv::default());
        let (store, _rt) = store_over(kv.clone(), Arc::new(MemVec::default()));
        let cfg = kludge_config::NotesConfig::default();
        let req = NewNote {
            title: "Decision: retry the adapter".into(),
            template: Some("decision".into()),
            links: vec!["kludge:crates/kludge-dap/src/manager.rs#run_actor".into()],
            tags: vec!["dap".into()],
            ..Default::default()
        };
        let id = add_note(&store, &req, &cfg).unwrap();
        let (_, p) = store.list().into_iter().find(|(i, _)| *i == id).unwrap();
        assert_eq!(p.title, "Decision: retry the adapter");
        assert_eq!(p.tags, vec!["dap", "decision", "repo:kludge"]);
        assert_eq!(p.category.as_deref(), Some("decisions"));
        assert!(p.body_md.starts_with("## Context\n"), "{}", p.body_md);
        assert!(
            p.body_md
                .contains("## Links\n- [[kludge:crates/kludge-dap/src/manager.rs#run_actor]]")
        );
        let rows = kludge_tab_api::code_links::rows_from(
            kludge_storage::KvStore::iter(kv.as_ref(), kludge_tab_api::code_links::TABLE, 0, 99)
                .unwrap(),
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].symbol, "run_actor");
        assert_eq!(rows[0].refs[0].id, id);
        // A body replaces the template's text; the links are added.
        let req = NewNote {
            title: "Plain".into(),
            links: vec!["a.rs".into()],
            body: Some("text".into()),
            ..Default::default()
        };
        let p = compose(&store, &req, &cfg).unwrap();
        assert_eq!(p.body_md, "text\n\n## Links\n- [[a.rs]]\n");
        assert!(p.tags.is_empty() && p.category.is_none());
        // An unknown template / no title are refused.
        let bad = NewNote {
            title: "x".into(),
            template: Some("nope".into()),
            ..Default::default()
        };
        assert!(compose(&store, &bad, &cfg).is_err());
        assert!(compose(&store, &NewNote::default(), &cfg).is_err());
    }

    /// A user's own `decision` template wins over the built-in.
    #[test]
    fn a_users_decision_template_wins() {
        let (store, _rt) = store_over(Arc::new(MemKv::default()), Arc::new(MemVec::default()));
        let tpl = NotePayload {
            title: "decision".into(),
            body_md: "# {{title}}\n\nWhy: \n\n{{links}}\n".into(),
            tags: vec!["adr".into()],
            pinned: false,
            attachments: Vec::new(),
            category: Some("templates".into()),
            created_at: 1,
            updated_at: 1,
            source_path: None,
            conflict: false,
        };
        store.upsert("tpl", &tpl).unwrap();
        let req = NewNote {
            title: "Decision: x".into(),
            template: Some("decision".into()),
            links: vec!["web:src/a.ts#f".into()],
            ..Default::default()
        };
        let p = compose(&store, &req, &kludge_config::NotesConfig::default()).unwrap();
        assert_eq!(p.body_md, "Why: \n\n- [[web:src/a.ts#f]]");
        assert_eq!(p.tags, vec!["adr", "decision", "repo:web"]);
    }
}
