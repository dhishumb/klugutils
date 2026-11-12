//! Operations on env values that are more than one query: skeletons
//! from a sample, re-sync, placeholder detection, the editor round-trip.

use std::collections::BTreeMap;

use crate::{
    db::Db,
    envfile::EnvDoc,
    model::{App, EnvName, EnvVar},
};

/// A sample value that is not a real default: empty, `<...>`,
/// `your-...`, `changeme`, `xxx`, `todo`, `replace...`, `example`.
pub fn is_placeholder(v: &str) -> bool {
    let t = v.trim();
    if t.is_empty() || (t.starts_with('<') && t.ends_with('>')) || t.starts_with("${") {
        return true;
    }
    let l = t.to_ascii_lowercase();
    l.starts_with("your") && (l.len() == 4 || matches!(l.as_bytes()[4], b'-' | b'_' | b' '))
        || l == "changeme"
        || l == "change-me"
        || l == "change_me"
        || (l.len() >= 3 && l.chars().all(|c| c == 'x'))
        || l == "todo"
        || l.starts_with("replace")
        || l.contains("example.com") && l.contains('@')
        || l == "..."
}

/// The vars of a sample as the four envs start out: keys, comments and
/// positions from the sample; a value kept only when it is neither a
/// secret nor a placeholder.
pub fn skeleton_from_sample(sample_text: &str) -> Vec<EnvVar> {
    EnvDoc::parse(sample_text)
        .to_vars()
        .into_iter()
        .map(|mut v| {
            if v.secret || is_placeholder(&v.value) {
                v.value.clear();
            }
            v
        })
        .collect()
}

/// What a re-sync did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ResyncCounts {
    /// Keys in the sample that no env had; now blank (or the sample's
    /// non-secret default) in every env.
    pub added: usize,
    /// Keys whose comment / required flag was refreshed from the sample.
    pub refreshed: usize,
}

/// Add the sample's keys that are missing from each env, without
/// touching any existing value. Comments and positions of existing keys
/// are refreshed so the exported file keeps the sample's shape.
pub fn resync(db: &Db, app: &App, sample_text: &str) -> anyhow::Result<ResyncCounts> {
    let id = app
        .id
        .ok_or_else(|| anyhow::anyhow!("app {} is not stored", app.app_id))?;
    let skeleton = skeleton_from_sample(sample_text);
    let mut counts = ResyncCounts::default();
    for env in EnvName::ALL {
        let existing: BTreeMap<String, EnvVar> = db
            .env_list(id, env)?
            .into_iter()
            .map(|v| (v.key.clone(), v))
            .collect();
        for v in &skeleton {
            match existing.get(&v.key) {
                None => {
                    db.env_upsert(id, env, v)?;
                    counts.added += 1;
                }
                Some(have) => {
                    if have.comment != v.comment
                        || have.required != v.required
                        || have.position != v.position
                    {
                        let mut refreshed = have.clone();
                        refreshed.comment = v.comment.clone();
                        refreshed.required = v.required;
                        refreshed.position = v.position;
                        db.env_upsert(id, env, &refreshed)?;
                        counts.refreshed += 1;
                    }
                }
            }
        }
    }
    Ok(counts)
}

/// What importing edited text did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportCounts {
    pub added: usize,
    pub changed: usize,
    pub removed: usize,
    pub errors: usize,
}

/// Replace one env's values with what the user's editor wrote: keys in
/// the text are upserted (position from the text, comment block kept),
/// keys no longer in the text are removed. Lines that failed to parse
/// are counted and skipped, never destructive.
pub fn import_text(
    db: &Db,
    app_row_id: i64,
    env: EnvName,
    text: &str,
) -> anyhow::Result<ImportCounts> {
    let doc = EnvDoc::parse(text);
    let mut counts = ImportCounts {
        errors: doc.errors().len(),
        ..Default::default()
    };
    let existing: BTreeMap<String, EnvVar> = db
        .env_list(app_row_id, env)?
        .into_iter()
        .map(|v| (v.key.clone(), v))
        .collect();
    let incoming = doc.to_vars();
    for v in &incoming {
        match existing.get(&v.key) {
            None => {
                db.env_upsert(app_row_id, env, v)?;
                counts.added += 1;
            }
            Some(have) => {
                if have.value != v.value || have.position != v.position || have.comment != v.comment
                {
                    let mut nv = v.clone();
                    nv.required = have.required;
                    db.env_upsert(app_row_id, env, &nv)?;
                    if have.value != v.value {
                        counts.changed += 1;
                    }
                }
            }
        }
    }
    if counts.errors == 0 {
        for key in existing.keys() {
            if !incoming.iter().any(|v| &v.key == key) {
                db.env_remove(app_row_id, env, key)?;
                counts.removed += 1;
            }
        }
    }
    Ok(counts)
}

/// Merge `.env` text into one env: keys in the text are added, values
/// that differ are overwritten, keys not in the text are left alone
/// (unlike [`import_text`], which mirrors an edited file). A blank
/// value in the text never clears a stored one. For an existing `.env`
/// at onboarding, a file from a secrets tool, or a teammate's copy.
pub fn import_values(
    db: &Db,
    app_row_id: i64,
    env: EnvName,
    text: &str,
) -> anyhow::Result<ImportCounts> {
    let doc = EnvDoc::parse(text);
    let mut counts = ImportCounts {
        errors: doc.errors().len(),
        ..Default::default()
    };
    let existing: BTreeMap<String, EnvVar> = db
        .env_list(app_row_id, env)?
        .into_iter()
        .map(|v| (v.key.clone(), v))
        .collect();
    let mut next_pos = existing.values().map(|v| v.position).max().unwrap_or(-1) + 1;
    for v in doc.to_vars() {
        match existing.get(&v.key) {
            None => {
                let mut nv = v.clone();
                nv.position = next_pos;
                next_pos += 1;
                db.env_upsert(app_row_id, env, &nv)?;
                counts.added += 1;
            }
            Some(have) if !v.value.is_empty() && have.value != v.value => {
                db.env_set_value(app_row_id, env, &v.key, &v.value)?;
                counts.changed += 1;
            }
            Some(_) => {}
        }
    }
    Ok(counts)
}

/// [`import_values`] from a file on disk.
pub fn import_file(
    db: &Db,
    app_row_id: i64,
    env: EnvName,
    path: &std::path::Path,
) -> anyhow::Result<ImportCounts> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| anyhow::anyhow!("read {}: {e}", path.display()))?;
    import_values(db, app_row_id, env, &text)
}

/// `.env` text for one env of an app, as the launcher writes it and the
/// editor sees it.
pub fn export_text(db: &Db, app_row_id: i64, env: EnvName) -> anyhow::Result<String> {
    Ok(crate::envfile::render_vars(&db.env_list(app_row_id, env)?))
}

/// The four envs of an app as one file for the editor (the Env tab's
/// `A`): a header comment, then `[local]`, `[dev]`, `[qa]`, `[prod]`,
/// each holding that env's [`export_text`]. [`split_sections`] reads it
/// back.
pub fn export_all_text(
    db: &Db,
    app_row_id: i64,
    slug: &str,
    app_id: &str,
) -> anyhow::Result<String> {
    let mut out = format!(
        "# issei: {slug} / {app_id} — all four envs; edit under each [env], save and close\n"
    );
    for env in EnvName::ALL {
        out.push_str(&format!("\n[{env}]\n"));
        out.push_str(&export_text(db, app_row_id, env)?);
    }
    Ok(out)
}

/// The `[env]` this line heads, if it is a section header: a line that
/// is `[…]` after trim. `Some(Err)` = a header naming no env.
fn section_header(line: &str) -> Option<Result<EnvName, String>> {
    let t = line.trim();
    let name = t.strip_prefix('[')?.strip_suffix(']')?;
    Some(name.parse::<EnvName>().map_err(|_| {
        format!("unknown section `{t}` (the sections are [local], [dev], [qa], [prod])")
    }))
}

/// Split the all-envs file into each env's text, in file order. Blank
/// and comment lines before the first header are skipped; an env with
/// no section is not in the result (left as it is). An unknown or
/// repeated header, or other text before the first header, is an
/// error: the caller imports nothing.
pub fn split_sections(text: &str) -> Result<Vec<(EnvName, String)>, String> {
    let mut out: Vec<(EnvName, String)> = Vec::new();
    for (i, line) in text.lines().enumerate() {
        match section_header(line) {
            Some(Err(e)) => return Err(format!("line {}: {e}", i + 1)),
            Some(Ok(env)) => {
                if out.iter().any(|(e, _)| *e == env) {
                    return Err(format!("line {}: [{env}] appears twice", i + 1));
                }
                out.push((env, String::new()));
            }
            None => match out.last_mut() {
                Some((_, body)) => {
                    body.push_str(line);
                    body.push('\n');
                }
                None => {
                    let t = line.trim();
                    // The line itself is not quoted: it may hold a secret,
                    // and notices are logged.
                    if !t.is_empty() && !t.starts_with('#') {
                        return Err(format!(
                            "line {}: text before the first [env] header",
                            i + 1
                        ));
                    }
                }
            },
        }
    }
    // The blank line that separates one section from the next header
    // is layout, not part of the env.
    for (_, body) in &mut out {
        let kept = body.trim_end_matches(['\n', ' ', '\t', '\r']).len();
        body.truncate(kept);
        if !body.is_empty() {
            body.push('\n');
        }
    }
    Ok(out)
}

/// [`import_text`] for each section of the all-envs file. A file that
/// does not split ([`split_sections`]) imports nothing and is an error.
pub fn import_all_text(
    db: &Db,
    app_row_id: i64,
    text: &str,
) -> anyhow::Result<Vec<(EnvName, ImportCounts)>> {
    let sections = split_sections(text).map_err(|e| anyhow::anyhow!("{e}"))?;
    sections
        .into_iter()
        .map(|(env, body)| Ok((env, import_text(db, app_row_id, env, &body)?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AppKind, Project};
    use std::path::PathBuf;

    #[test]
    fn placeholders() {
        for v in [
            "",
            "<fill me>",
            "your-api-key",
            "your_key",
            "changeme",
            "xxxx",
            "TODO",
            "replace-with-real",
            "${VAR}",
            "...",
        ] {
            assert!(is_placeholder(v), "{v:?}");
        }
        for v in [
            "3000",
            "postgres://localhost/db",
            "info",
            "yourself",
            "xylophone",
        ] {
            assert!(!is_placeholder(v), "{v:?}");
        }
    }

    #[test]
    fn import_values_merges_without_removing_or_blanking() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        let draft = crate::detect::scan(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/node-single"),
            &crate::config::Config::default(),
        )
        .unwrap();
        let (project, _) = crate::onboard::onboard(&db, draft).unwrap();
        let id = project.apps[0].id.unwrap();
        let c = import_values(&db, id, EnvName::Qa, "PORT=\nAPI_KEY=k\nNEW=1\nNEW2=\n").unwrap();
        assert_eq!((c.added, c.changed, c.removed, c.errors), (2, 1, 0, 0));
        let get = |k: &str| db.env_get(id, EnvName::Qa, k).unwrap().unwrap();
        assert_eq!(get("PORT").value, "3000", "a blank never clears a value");
        assert_eq!(get("API_KEY").value, "k");
        assert_eq!(get("NEW").value, "1");
        assert_eq!(get("NEW2").value, "");
        assert!(get("NEW").position > get("DATABASE_URL").position);
        assert_eq!(db.env_list(id, EnvName::Qa).unwrap().len(), 6);
        // Importing again changes nothing.
        let c = import_values(&db, id, EnvName::Qa, "API_KEY=k\n").unwrap();
        assert_eq!((c.added, c.changed), (0, 0));
    }

    #[test]
    fn skeleton_blanks_secrets_and_placeholders() {
        let vars = skeleton_from_sample("PORT=3000\nAPI_KEY=abc\nNAME=your-name\nLOG=info\n");
        let pairs: Vec<(&str, &str)> = vars
            .iter()
            .map(|v| (v.key.as_str(), v.value.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("PORT", "3000"),
                ("API_KEY", ""),
                ("NAME", ""),
                ("LOG", "info")
            ]
        );
    }

    fn stored_app() -> (tempfile::TempDir, Db, App) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        let mut p = Project {
            id: None,
            slug: "p".into(),
            name: "p".into(),
            root: PathBuf::from("/tmp/p"),
            apps: vec![App::new("a", ".", AppKind::Node)],
            added_at: String::new(),
        };
        db.insert_project(&mut p).unwrap();
        let app = p.apps.remove(0);
        (dir, db, app)
    }

    #[test]
    fn resync_adds_without_clobbering() {
        let (_d, db, app) = stored_app();
        let id = app.id.unwrap();
        let c = resync(&db, &app, "# p\nPORT=3000\nA=1\n").unwrap();
        assert_eq!(
            c,
            ResyncCounts {
                added: 8,
                refreshed: 0
            }
        );
        db.env_set_value(id, EnvName::Prod, "A", "prod-value")
            .unwrap();
        let c = resync(&db, &app, "# p (required)\nPORT=3000\nNEW=x\nA=1\n").unwrap();
        assert_eq!(c.added, 4, "NEW in four envs");
        assert!(
            c.refreshed >= 4,
            "PORT comment / A position refreshed: {c:?}"
        );
        assert_eq!(
            db.env_get(id, EnvName::Prod, "A").unwrap().unwrap().value,
            "prod-value"
        );
        assert!(
            db.env_get(id, EnvName::Prod, "PORT")
                .unwrap()
                .unwrap()
                .required
        );
        assert_eq!(
            db.env_get(id, EnvName::Dev, "NEW").unwrap().unwrap().value,
            "x"
        );
    }

    #[test]
    fn export_import_round_trip_and_diff() {
        let (_d, db, app) = stored_app();
        let id = app.id.unwrap();
        resync(&db, &app, "# port\nPORT=3000\nA=1\nB=2\n").unwrap();
        let text = export_text(&db, id, EnvName::Local).unwrap();
        assert_eq!(text, "# port\nPORT=3000\nA=1\nB=2\n");
        let edited = "# port\nPORT=3001\nB=2\nC=new\n";
        let c = import_text(&db, id, EnvName::Local, edited).unwrap();
        assert_eq!(
            c,
            ImportCounts {
                added: 1,
                changed: 1,
                removed: 1,
                errors: 0
            }
        );
        assert_eq!(export_text(&db, id, EnvName::Local).unwrap(), edited);
        // A parse error: nothing is removed.
        let c = import_text(&db, id, EnvName::Local, "PORT=1\nthis is broken\n").unwrap();
        assert_eq!(c.errors, 1);
        assert_eq!(c.removed, 0);
        assert_eq!(db.env_list(id, EnvName::Local).unwrap().len(), 3);
    }

    #[test]
    fn split_sections_reads_each_env_and_skips_the_header_comment() {
        let text = "# issei: p / a\n\n[local]\n# port\nPORT=1\n\n[qa]\nPORT=3\n\n\n[dev]\n";
        let s = split_sections(text).unwrap();
        assert_eq!(
            s,
            vec![
                (EnvName::Local, "# port\nPORT=1\n".to_string()),
                (EnvName::Qa, "PORT=3\n".to_string()),
                (EnvName::Dev, String::new()),
            ]
        );
        // Headers are trimmed; a comment that mentions a section is not one.
        let s = split_sections("  [prod]  \n# [dev]\nA=1\n").unwrap();
        assert_eq!(s, vec![(EnvName::Prod, "# [dev]\nA=1\n".to_string())]);
    }

    #[test]
    fn split_sections_refuses_unknown_duplicate_and_text_before_a_header() {
        let e = split_sections("[local]\nA=1\n[staging]\nA=2\n").unwrap_err();
        assert!(e.contains("line 3") && e.contains("[staging]"), "{e}");
        let e = split_sections("[local]\nA=1\n[local]\nA=2\n").unwrap_err();
        assert!(e.contains("twice"), "{e}");
        let e = split_sections("# fine\nAPI_KEY=hunter2\n[local]\n").unwrap_err();
        assert!(e.contains("line 2") && e.contains("before"), "{e}");
        assert!(!e.contains("hunter2"), "the line is never quoted: {e}");
    }

    #[test]
    fn all_envs_round_trip_and_import() {
        let (_d, db, app) = stored_app();
        let id = app.id.unwrap();
        resync(&db, &app, "# port\nPORT=3000\nA=1\n").unwrap();
        db.env_set_value(id, EnvName::Prod, "A", "p").unwrap();
        let text = export_all_text(&db, id, "p", "a").unwrap();
        assert!(text.starts_with("# issei: p / a"), "{text}");
        // Unchanged: nothing moves.
        for (_, c) in import_all_text(&db, id, &text).unwrap() {
            assert_eq!(c, ImportCounts::default());
        }
        // Each section goes to its env; a missing section is untouched.
        let edited = "# top\n[local]\n# port\nPORT=1\n\n[prod]\nPORT=4\nA=p\nB=new\n";
        let got = import_all_text(&db, id, edited).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].0, EnvName::Local);
        assert_eq!((got[0].1.changed, got[0].1.removed), (1, 1));
        assert_eq!((got[1].1.added, got[1].1.changed), (1, 1));
        let get = |e, k: &str| db.env_get(id, e, k).unwrap().map(|v| v.value);
        assert_eq!(get(EnvName::Local, "PORT").as_deref(), Some("1"));
        assert_eq!(get(EnvName::Local, "A"), None);
        assert_eq!(get(EnvName::Prod, "B").as_deref(), Some("new"));
        assert_eq!(get(EnvName::Dev, "A").as_deref(), Some("1"));
        assert_eq!(get(EnvName::Qa, "PORT").as_deref(), Some("3000"));
        // A bad file imports nothing, not even its good sections.
        assert!(import_all_text(&db, id, "[dev]\nA=9\n[nope]\n").is_err());
        assert_eq!(get(EnvName::Dev, "A").as_deref(), Some("1"));
    }
}
