//! Env hygiene across every project: blanks, drift between envs and
//! against the sample, duplicate ports, unparsable samples.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{
    db::Db,
    envfile::EnvDoc,
    model::{EnvName, Project},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LintKind {
    /// A value is empty (an error when the key is required).
    Blank,
    /// The key exists in some envs but not this one.
    MissingInEnv,
    /// The sample has a key the store does not.
    MissingVsSample,
    /// The store has a key the sample does not.
    ExtraVsSample,
    /// Two apps use the same port in the same env.
    DuplicatePort,
    /// The sample has lines that do not parse.
    SampleParseError,
    /// The app has no sample at all.
    NoSample,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Warn,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub severity: Severity,
    pub kind: LintKind,
    pub project: String,
    pub app_id: String,
    pub app_row_id: i64,
    pub env: Option<EnvName>,
    pub key: Option<String>,
    pub detail: String,
}

impl LintKind {
    pub fn label(self) -> &'static str {
        match self {
            LintKind::Blank => "blank",
            LintKind::MissingInEnv => "missing in env",
            LintKind::MissingVsSample => "missing vs sample",
            LintKind::ExtraVsSample => "extra vs sample",
            LintKind::DuplicatePort => "duplicate port",
            LintKind::SampleParseError => "sample parse error",
            LintKind::NoSample => "no sample",
        }
    }
}

/// Run every check over the stored projects.
pub fn lint(db: &Db, projects: &[Project]) -> anyhow::Result<Vec<Finding>> {
    let rows = db.env_all()?;
    let mut out = Vec::new();

    // Index: (app_row_id) -> env -> key -> var
    let mut by_app: BTreeMap<i64, BTreeMap<EnvName, BTreeMap<String, crate::model::EnvVar>>> =
        BTreeMap::new();
    let mut meta: BTreeMap<i64, (String, String, Option<String>)> = BTreeMap::new();
    for r in &rows {
        by_app
            .entry(r.app_row_id)
            .or_default()
            .entry(r.env)
            .or_default()
            .insert(r.var.key.clone(), r.var.clone());
        meta.entry(r.app_row_id)
            .or_insert_with(|| (r.project_slug.clone(), r.app_id.clone(), r.port_key.clone()));
    }

    // Blanks and cross-env drift.
    for (app_row_id, envs) in &by_app {
        let (project, app_id, _) = &meta[app_row_id];
        let all_keys: BTreeSet<&String> = envs.values().flat_map(|m| m.keys()).collect();
        for env in EnvName::ALL {
            let vars = envs.get(&env);
            for key in &all_keys {
                match vars.and_then(|m| m.get(*key)) {
                    None => out.push(Finding {
                        severity: Severity::Warn,
                        kind: LintKind::MissingInEnv,
                        project: project.clone(),
                        app_id: app_id.clone(),
                        app_row_id: *app_row_id,
                        env: Some(env),
                        key: Some((*key).clone()),
                        detail: "present in other envs".into(),
                    }),
                    Some(v) if v.value.is_empty() => out.push(Finding {
                        severity: if v.required {
                            Severity::Error
                        } else {
                            Severity::Warn
                        },
                        kind: LintKind::Blank,
                        project: project.clone(),
                        app_id: app_id.clone(),
                        app_row_id: *app_row_id,
                        env: Some(env),
                        key: Some((*key).clone()),
                        detail: if v.required {
                            "required".into()
                        } else {
                            String::new()
                        },
                    }),
                    Some(_) => {}
                }
            }
        }
    }

    // Duplicate ports per env across all apps.
    for env in EnvName::ALL {
        let mut ports: BTreeMap<String, Vec<i64>> = BTreeMap::new();
        for (app_row_id, envs) in &by_app {
            let Some(pk) = &meta[app_row_id].2 else {
                continue;
            };
            if let Some(v) = envs.get(&env).and_then(|m| m.get(pk))
                && !v.value.trim().is_empty()
            {
                ports
                    .entry(v.value.trim().to_string())
                    .or_default()
                    .push(*app_row_id);
            }
        }
        for (port, apps) in ports {
            if apps.len() < 2 {
                continue;
            }
            let names: Vec<String> = apps
                .iter()
                .map(|id| format!("{}/{}", meta[id].0, meta[id].1))
                .collect();
            for id in &apps {
                out.push(Finding {
                    severity: Severity::Error,
                    kind: LintKind::DuplicatePort,
                    project: meta[id].0.clone(),
                    app_id: meta[id].1.clone(),
                    app_row_id: *id,
                    env: Some(env),
                    key: meta[id].2.clone(),
                    detail: format!(
                        "port {port} also used by {}",
                        names
                            .iter()
                            .filter(|n| **n != format!("{}/{}", meta[id].0, meta[id].1))
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                });
            }
        }
    }

    // Against the sample on disk.
    for p in projects {
        for a in &p.apps {
            let Some(id) = a.id else {
                continue;
            };
            let Some(sample) = &a.sample else {
                out.push(Finding {
                    severity: Severity::Warn,
                    kind: LintKind::NoSample,
                    project: p.slug.clone(),
                    app_id: a.app_id.clone(),
                    app_row_id: id,
                    env: None,
                    key: None,
                    detail: "no env sample in the repo".into(),
                });
                continue;
            };
            let text = match std::fs::read_to_string(p.root.join(sample)) {
                Ok(t) => t,
                Err(e) => {
                    out.push(Finding {
                        severity: Severity::Warn,
                        kind: LintKind::NoSample,
                        project: p.slug.clone(),
                        app_id: a.app_id.clone(),
                        app_row_id: id,
                        env: None,
                        key: None,
                        detail: format!("{}: {e}", sample.display()),
                    });
                    continue;
                }
            };
            let doc = EnvDoc::parse(&text);
            for (line, err) in doc.errors() {
                out.push(Finding {
                    severity: Severity::Error,
                    kind: LintKind::SampleParseError,
                    project: p.slug.clone(),
                    app_id: a.app_id.clone(),
                    app_row_id: id,
                    env: None,
                    key: None,
                    detail: format!("{}:{line}: {err}", sample.display()),
                });
            }
            let sample_keys: BTreeSet<String> = doc.keys().into_iter().map(String::from).collect();
            let stored: BTreeSet<String> = by_app
                .get(&id)
                .map(|envs| envs.values().flat_map(|m| m.keys().cloned()).collect())
                .unwrap_or_default();
            for k in sample_keys.difference(&stored) {
                out.push(Finding {
                    severity: Severity::Warn,
                    kind: LintKind::MissingVsSample,
                    project: p.slug.clone(),
                    app_id: a.app_id.clone(),
                    app_row_id: id,
                    env: None,
                    key: Some(k.clone()),
                    detail: "in the sample, not in the store (re-sync adds it)".into(),
                });
            }
            for k in stored.difference(&sample_keys) {
                out.push(Finding {
                    severity: Severity::Warn,
                    kind: LintKind::ExtraVsSample,
                    project: p.slug.clone(),
                    app_id: a.app_id.clone(),
                    app_row_id: id,
                    env: None,
                    key: Some(k.clone()),
                    detail: "in the store, not in the sample".into(),
                });
            }
        }
    }

    out.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then(a.project.cmp(&b.project))
            .then(a.app_id.cmp(&b.app_id))
            .then(a.kind.cmp(&b.kind))
            .then(a.env.cmp(&b.env))
            .then(a.key.cmp(&b.key))
    });
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        detect,
        model::{App, AppKind, EnvVar},
    };
    use std::path::PathBuf;

    #[test]
    fn finds_blanks_drift_duplicates_and_sample_diffs() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        // Two projects whose local PORT collide.
        let cfg = crate::config::Config::default();
        let d1 = detect::scan(&detect::fixture("node-single"), &cfg).unwrap();
        let (p1, _) = crate::onboard::onboard(&db, d1).unwrap();
        let mut p2 = Project {
            id: None,
            slug: "other".into(),
            name: "other".into(),
            root: PathBuf::from("/tmp/other"),
            apps: vec![{
                let mut a = App::new("svc", ".", AppKind::Python);
                a.port_key = Some("PORT".into());
                a
            }],
            added_at: String::new(),
        };
        db.insert_project(&mut p2).unwrap();
        let svc = p2.apps[0].id.unwrap();
        db.env_upsert(svc, EnvName::Local, &EnvVar::new("PORT", "3000"))
            .unwrap();
        db.env_upsert(svc, EnvName::Local, &EnvVar::new("ONLY_LOCAL", "1"))
            .unwrap();
        db.env_upsert(svc, EnvName::Dev, &EnvVar::new("PORT", "3001"))
            .unwrap();

        let projects = db.list_projects().unwrap();
        let findings = lint(&db, &projects).unwrap();
        let has = |kind: LintKind, app: &str, env: Option<EnvName>, key: Option<&str>| {
            findings.iter().any(|f| {
                f.kind == kind && f.app_id == app && f.env == env && f.key.as_deref() == key
            })
        };
        // node-single: API_KEY blank (secret) in all envs, required PORT filled.
        assert!(has(
            LintKind::Blank,
            "web",
            Some(EnvName::Prod),
            Some("API_KEY")
        ));
        assert!(!has(
            LintKind::Blank,
            "web",
            Some(EnvName::Local),
            Some("PORT")
        ));
        // svc: ONLY_LOCAL missing in dev/qa/prod; PORT missing in qa/prod.
        assert!(has(
            LintKind::MissingInEnv,
            "svc",
            Some(EnvName::Qa),
            Some("ONLY_LOCAL")
        ));
        assert!(has(
            LintKind::MissingInEnv,
            "svc",
            Some(EnvName::Prod),
            Some("PORT")
        ));
        // Duplicate local port 3000 across both apps.
        assert!(has(
            LintKind::DuplicatePort,
            "web",
            Some(EnvName::Local),
            Some("PORT")
        ));
        assert!(has(
            LintKind::DuplicatePort,
            "svc",
            Some(EnvName::Local),
            Some("PORT")
        ));
        assert!(!has(
            LintKind::DuplicatePort,
            "svc",
            Some(EnvName::Dev),
            Some("PORT")
        ));
        // svc has no sample.
        assert!(has(LintKind::NoSample, "svc", None, None));
        // web: add an extra key → ExtraVsSample; remove one → MissingVsSample.
        let web = p1.apps[0].id.unwrap();
        db.env_upsert(web, EnvName::Local, &EnvVar::new("EXTRA", "1"))
            .unwrap();
        db.env_remove_key(web, "NODE_ENV").unwrap();
        let findings = lint(&db, &projects).unwrap();
        assert!(
            findings
                .iter()
                .any(|f| f.kind == LintKind::ExtraVsSample && f.key.as_deref() == Some("EXTRA"))
        );
        assert!(
            findings.iter().any(
                |f| f.kind == LintKind::MissingVsSample && f.key.as_deref() == Some("NODE_ENV")
            )
        );
        // Errors sort first.
        assert_eq!(findings[0].severity, Severity::Error);
    }

    #[test]
    fn sample_parse_errors_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        let repo = tempfile::tempdir().unwrap();
        std::fs::write(
            repo.path().join("package.json"),
            r#"{"name":"x","scripts":{"dev":"node a.js"}}"#,
        )
        .unwrap();
        std::fs::write(repo.path().join(".env.example"), "PORT=1\nbroken line\n").unwrap();
        let d = detect::scan(repo.path(), &crate::config::Config::default()).unwrap();
        crate::onboard::onboard(&db, d).unwrap();
        let projects = db.list_projects().unwrap();
        let findings = lint(&db, &projects).unwrap();
        assert!(
            findings
                .iter()
                .any(|f| f.kind == LintKind::SampleParseError && f.detail.contains(":2:"))
        );
    }
}
