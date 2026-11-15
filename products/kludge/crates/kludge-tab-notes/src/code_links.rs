//! The writer side of `notes/code_links` (the shape is
//! `kludge_tab_api::code_links`): every code link in every note, rebuilt
//! whole wherever the backlinks are (the tab's `reload`, `kludge notes
//! add`), so a trash, a delete or an edit drops what it removed. The
//! editor reads the table (`<leader> t n`, `[editor] note_links`) and polls
//! its `_gen` row.

use std::collections::{BTreeMap, HashSet};

use kludge_storage::KvStore;
use kludge_tab_api::code_links::{self as api, LinkRef};

use crate::NotePayload;
use crate::links::{code_link, links_in_line};

/// `(repo, path, symbol)` -> the notes' lines linking it.
pub(crate) type CodeLinkMap = BTreeMap<(String, String, String), Vec<LinkRef>>;

/// Every code link in `notes` (`(id, payload)`), one entry per (note,
/// line) under each target. A target naming a note title is a note link,
/// not code.
pub(crate) fn build<'a>(
    notes: impl IntoIterator<Item = (&'a String, &'a NotePayload)> + Clone,
) -> CodeLinkMap {
    let titles: HashSet<String> = notes
        .clone()
        .into_iter()
        .map(|(_, p)| p.title.to_lowercase())
        .collect();
    let mut out: CodeLinkMap = BTreeMap::new();
    for (id, p) in notes {
        for (i, line) in p.body_md.lines().enumerate() {
            for (_, _, inner) in links_in_line(line) {
                let Some(k) = code_link(inner, &titles) else {
                    continue;
                };
                let r = LinkRef {
                    id: id.clone(),
                    title: p.title.clone(),
                    line: i as u32 + 1,
                };
                let refs = out.entry(k).or_default();
                if !refs.contains(&r) {
                    refs.push(r);
                }
            }
        }
    }
    for refs in out.values_mut() {
        refs.sort();
    }
    out
}

/// What the table holds now (`_gen` left out).
pub(crate) fn read(kv: &dyn KvStore) -> CodeLinkMap {
    api::rows_from(kv.iter(api::TABLE, 0, usize::MAX).unwrap_or_default())
        .into_iter()
        .map(|r| ((r.repo, r.path, r.symbol), r.refs))
        .collect()
}

/// Write `map` as the whole table and bump `_gen` - unless the table
/// already holds exactly that (then nothing is written and readers don't
/// re-read). Returns whether it wrote.
pub(crate) fn write(kv: &dyn KvStore, map: &CodeLinkMap) -> bool {
    if read(kv) == *map {
        return false;
    }
    let generation = api::decode_gen(kv.get(api::TABLE, api::GEN_KEY).ok().flatten().as_deref());
    let mut rows: Vec<(Vec<u8>, Vec<u8>)> = map
        .iter()
        .map(|((r, p, s), refs)| (api::key(r, p, s), api::encode_refs(refs)))
        .collect();
    rows.push((
        api::GEN_KEY.to_vec(),
        (generation + 1).to_string().into_bytes(),
    ));
    let _ = kv.clear(api::TABLE);
    kv.put_many(api::TABLE, &rows).is_ok()
}

/// Rebuild the table from `notes`.
pub(crate) fn rebuild<'a>(
    kv: &dyn KvStore,
    notes: impl IntoIterator<Item = (&'a String, &'a NotePayload)> + Clone,
) -> bool {
    write(kv, &build(notes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::MemKv;

    fn note(title: &str, body: &str) -> NotePayload {
        NotePayload {
            title: title.into(),
            body_md: body.into(),
            tags: Vec::new(),
            pinned: false,
            attachments: Vec::new(),
            category: None,
            created_at: 1,
            updated_at: 1,
            source_path: None,
            conflict: false,
        }
    }

    #[test]
    fn code_links_are_keyed_by_repo_path_symbol() {
        let notes = vec![
            (
                "a".to_string(),
                note(
                    "A",
                    "see [[kludge:src/x.rs#run]]\n[[x.rs]] and [[B]]\nagain [[kludge:src/x.rs#run]]",
                ),
            ),
            ("b".to_string(), note("B", "[[x.rs#run|the runner]]")),
            ("c".to_string(), note("src/notes.md", "")),
        ];
        let map = build(notes.iter().map(|(i, p)| (i, p)));
        let keys: Vec<_> = map.keys().cloned().collect();
        assert_eq!(
            keys,
            vec![
                (String::new(), "x.rs".into(), String::new()),
                (String::new(), "x.rs".into(), "run".into()),
                ("kludge".into(), "src/x.rs".into(), "run".into()),
            ]
        );
        let lines: Vec<u32> = map[&("kludge".into(), "src/x.rs".into(), "run".into())]
            .iter()
            .map(|r| r.line)
            .collect();
        assert_eq!(lines, vec![1, 3]);
        let kv = MemKv::default();
        assert!(write(&kv, &map));
        assert_eq!(read(&kv), map);
        assert_eq!(
            api::decode_gen(kv.get(api::TABLE, api::GEN_KEY).unwrap().as_deref()),
            1
        );
        // The same again writes nothing and keeps the generation.
        assert!(!write(&kv, &map));
        assert_eq!(
            api::decode_gen(kv.get(api::TABLE, api::GEN_KEY).unwrap().as_deref()),
            1
        );
        assert!(write(&kv, &CodeLinkMap::new()));
        assert!(read(&kv).is_empty());
        assert_eq!(
            api::decode_gen(kv.get(api::TABLE, api::GEN_KEY).unwrap().as_deref()),
            2
        );
    }
}
