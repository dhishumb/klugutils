//! A project's folder in the gitops repo → its env values per
//! environment. Pure filesystem; nothing is stored here (`projenv`
//! stores what this reads).
//!
//! The folder holds a `values.yaml` (the base) and `envs/<env>/
//! values.yaml` per environment (`dit`, `pac`, `prod`, … whatever is
//! there). The env values are the plain `KEY: value` pairs of a mapping
//! named `environmentVars`, found at any depth. An environment's values
//! are the base's (when the project's `values.yaml` has the mapping)
//! with its own written over them; a key set to `null` there is unset.
//! Every name in that sentence is a setting ([`Layout`]); a project can
//! override each one. When nothing is found the error says what was
//! looked for, where, and which setting changes it.
//!
//! The files are read through [`files::Files`]: a folder on disk, or a
//! GitHub repo read through the user's `gh` ([`remote`]), so a project's
//! folder can be named by the repo's URL ([`locate`]) with nothing
//! cloned.

pub mod files;
pub mod input;
pub mod locate;
pub mod remote;
pub mod yaml;

use std::path::{Path, PathBuf};

use files::{Files, join};

use serde::{Deserialize, Serialize};

use crate::config::GitopsConfig;

/// A project's own answers to the layout questions, stored with it;
/// `None` = the setting.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LayoutOverride {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub values_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub values_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub envs_dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub values_files: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dev_env: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub qa_env: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prod_env: Option<String>,
}

impl LayoutOverride {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// `other`'s answers over these (a later onboarding changes only
    /// what it names).
    pub fn merged(&self, other: &LayoutOverride) -> LayoutOverride {
        LayoutOverride {
            values_key: other.values_key.clone().or(self.values_key.clone()),
            values_path: other.values_path.clone().or(self.values_path.clone()),
            envs_dir: other.envs_dir.clone().or(self.envs_dir.clone()),
            values_files: other.values_files.clone().or(self.values_files.clone()),
            dev_env: other.dev_env.clone().or(self.dev_env.clone()),
            qa_env: other.qa_env.clone().or(self.qa_env.clone()),
            prod_env: other.prod_env.clone().or(self.prod_env.clone()),
        }
    }

    /// `name = value` for every answer given, for a report.
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut put = |n: &str, v: &Option<String>| {
            if let Some(v) = v {
                out.push(format!("{n} = {v}"));
            }
        };
        put("values key", &self.values_key);
        put("values path", &self.values_path);
        put("envs folder", &self.envs_dir);
        put(
            "values files",
            &self.values_files.as_ref().map(|f| f.join(", ")),
        );
        put("dev env", &self.dev_env);
        put("qa env", &self.qa_env);
        put("prod env", &self.prod_env);
        out
    }
}

/// The layout one project is read with: the settings, the project's
/// answers over them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    pub values_key: String,
    pub values_path: Option<String>,
    pub envs_dir: String,
    pub values_files: Vec<String>,
    pub dev_env: String,
    pub qa_env: Option<String>,
    pub prod_env: Option<String>,
}

fn nonblank(s: &str) -> Option<String> {
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_string())
}

impl Layout {
    pub fn new(cfg: &GitopsConfig, o: &LayoutOverride) -> Self {
        let pick = |own: &Option<String>, set: &str, default: &str| {
            own.as_deref()
                .and_then(nonblank)
                .or_else(|| nonblank(set))
                .unwrap_or_else(|| default.to_string())
        };
        let files: Vec<String> = o
            .values_files
            .clone()
            .filter(|f| f.iter().any(|x| !x.trim().is_empty()))
            .unwrap_or_else(|| cfg.values_files.clone())
            .into_iter()
            .filter_map(|f| nonblank(&f))
            .collect();
        Layout {
            values_key: pick(&o.values_key, &cfg.values_key, "environmentVars"),
            // A project's empty answer clears a path the setting has.
            values_path: {
                let p = o
                    .values_path
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or_else(|| cfg.values_path.trim());
                (!p.is_empty()).then(|| p.to_string())
            },
            envs_dir: pick(&o.envs_dir, &cfg.envs_dir, "envs"),
            values_files: if files.is_empty() {
                vec!["values.yaml".into(), "values.yml".into()]
            } else {
                files
            },
            dev_env: pick(&o.dev_env, &cfg.dev_env, "dit"),
            qa_env: o
                .qa_env
                .as_deref()
                .and_then(nonblank)
                .or_else(|| nonblank(&cfg.qa_env)),
            prod_env: o
                .prod_env
                .as_deref()
                .and_then(nonblank)
                .or_else(|| nonblank(&cfg.prod_env)),
        }
    }

    /// `values.yaml|values.yml`, for messages.
    pub fn files_text(&self) -> String {
        self.values_files.join("|")
    }

    /// What is looked for, in words: the path when one is set, else the
    /// name at any depth.
    pub fn looked_for(&self) -> String {
        match &self.values_path {
            Some(p) => format!("the mapping at `{p}` (setting gitops-values-path)"),
            None => format!(
                "a mapping named `{}` (any case, at any depth; setting gitops-values-key)",
                self.values_key
            ),
        }
    }
}

/// Where one set of values came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// Relative to the gitops folder (`envs/dit/values.yaml`).
    pub file: PathBuf,
    /// Where in it (`pike.config.environmentVars`).
    pub found_at: String,
    pub keys: usize,
}

/// One environment's values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvValues {
    pub name: String,
    /// Its own values file, when it had the mapping (else only the base).
    pub own: Option<Source>,
    /// `KEY → value`, base first then its own over it, in file order.
    pub vars: Vec<(String, String)>,
}

/// What [`read`] found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Read {
    pub dir: PathBuf,
    pub base: Option<Source>,
    pub envs: Vec<EnvValues>,
    pub notes: Vec<String>,
}

impl Read {
    /// Every key any environment has.
    pub fn all_keys(&self) -> std::collections::BTreeSet<String> {
        self.envs
            .iter()
            .flat_map(|e| e.vars.iter().map(|(k, _)| k.clone()))
            .collect()
    }

    pub fn env(&self, name: &str) -> Option<&EnvValues> {
        self.envs.iter().find(|e| e.name == name)
    }
}

/// The settings that change what [`read`] looks for, for the end of an
/// error.
fn fix_hint(what: &str) -> String {
    match what {
        "key" => "if the values sit under another name, set it: issei settings set gitops-values-key <name> (this project only: --values-key <name>); to name the exact place: issei settings set gitops-values-path <a.b.c> (--values-path <a.b.c>)".into(),
        "envs" => "if the folder is named otherwise: issei settings set gitops-envs-folder <name> (this project only: --envs-dir <name>)".into(),
        "files" => "if the file is named otherwise: issei settings set gitops-values-files <name>,<name> (this project only: --values-file <name>)".into(),
        "path" => "name the one to read: issei settings set gitops-values-path <path> (this project only: --values-path <path>)".into(),
        _ => String::new(),
    }
}

/// `KEY → value` as read; `None` = set to null (unset).
type Pairs = Vec<(String, Option<String>)>;

/// The env mapping in one file, with where it was found: `Ok(None)`
/// when it is not there.
fn mapping_in(
    files: &dyn Files,
    file: &str,
    shown: &Path,
    layout: &Layout,
    notes: &mut Vec<String>,
) -> anyhow::Result<Option<(String, Pairs)>> {
    let text = files.read(file)?;
    let docs = yaml::parse(&text).map_err(|e| anyhow::anyhow!("{}: {e}", shown.display()))?;
    let mut hits: Vec<(String, &yaml::Value)> = Vec::new();
    for d in &docs {
        match &layout.values_path {
            Some(p) => {
                if let Some(v) = yaml::at_path(d, p) {
                    hits.push((p.clone(), v));
                }
            }
            None => hits.extend(yaml::find_key(d, &layout.values_key)),
        }
    }
    match hits.len() {
        0 => Ok(None),
        1 => {
            let (path, v) = hits.remove(0);
            if !matches!(
                v,
                yaml::Value::Map(_) | yaml::Value::Seq(_) | yaml::Value::Null
            ) {
                anyhow::bail!(
                    "{}: `{path}` is a single value, not a mapping of KEY: value; {}",
                    shown.display(),
                    fix_hint("path")
                );
            }
            let (pairs, skipped) = yaml::env_pairs(v);
            if !skipped.is_empty() {
                notes.push(format!(
                    "{}: {} not a plain value, skipped: {}",
                    shown.display(),
                    if skipped.len() == 1 {
                        "one entry is"
                    } else {
                        "entries are"
                    },
                    skipped.join(", ")
                ));
            }
            let mut ok = Vec::new();
            for (k, v) in pairs {
                if crate::envfile::is_valid_key(&k) {
                    ok.push((k, v));
                } else {
                    notes.push(format!(
                        "{}: `{k}` is not an env key name, skipped",
                        shown.display()
                    ));
                }
            }
            Ok(Some((path, ok)))
        }
        n => anyhow::bail!(
            "{}: {} is found {n} times ({}); {}",
            shown.display(),
            match &layout.values_path {
                Some(p) => format!("`{p}`"),
                None => format!("`{}`", layout.values_key),
            },
            hits.iter()
                .map(|(p, _)| p.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            fix_hint("path")
        ),
    }
}

/// Read a project's gitops folder: the base values file, then every
/// environment folder under the envs folder.
pub fn read(dir: &Path, layout: &Layout) -> anyhow::Result<Read> {
    if !dir.is_dir() {
        anyhow::bail!("gitops path {}: not a folder", dir.display());
    }
    let mut r = read_files(&files::Local::new(dir), "", layout)?;
    r.dir = dir.to_path_buf();
    Ok(r)
}

/// [`read`] through any [`Files`]: the project's folder is `top` in it.
/// `Read::dir` is the folder's label (a path, or a URL).
pub fn read_files(files: &dyn Files, top: &str, layout: &Layout) -> anyhow::Result<Read> {
    let label = files.label(top);
    if !files.is_dir(top) {
        anyhow::bail!("gitops path {label}: not a folder");
    }
    let mut notes = Vec::new();
    let base_file = files::values_file(files, top, layout);
    let rel_of = |f: &str| {
        PathBuf::from(
            f.strip_prefix(top)
                .map(|r| r.trim_start_matches('/'))
                .unwrap_or(f),
        )
    };
    let base = match &base_file {
        Some(f) => {
            let shown = rel_of(f);
            mapping_in(files, f, &shown, layout, &mut notes)?
                .map(|(path, pairs)| (shown, path, pairs))
        }
        None => None,
    };
    let envs_rel = join(top, &layout.envs_dir);
    if !files.is_dir(&envs_rel) {
        anyhow::bail!(
            "no `{}` folder in {} (environments are read from {}/<env>/{}); {}",
            layout.envs_dir,
            label,
            layout.envs_dir,
            layout.files_text(),
            fix_hint("envs")
        );
    }
    let mut names: Vec<String> = files
        .dirs(&envs_rel)?
        .into_iter()
        .filter(|n| !n.starts_with('.'))
        .collect();
    names.sort();
    if names.is_empty() {
        anyhow::bail!(
            "no environment folders in {} (expected {}/<env>/{}); {}",
            files.label(&envs_rel),
            layout.envs_dir,
            layout.files_text(),
            fix_hint("envs")
        );
    }
    let mut envs = Vec::new();
    let mut without_file = Vec::new();
    let mut without_mapping = Vec::new();
    for name in &names {
        let Some(file) = files::values_file(files, &join(&envs_rel, name), layout) else {
            without_file.push(name.clone());
            continue;
        };
        let shown = rel_of(&file);
        let own = mapping_in(files, &file, &shown, layout, &mut notes)?;
        if own.is_none() && base.is_none() {
            without_mapping.push(shown.display().to_string());
            continue;
        }
        let mut vars: Vec<(String, String)> = Vec::new();
        if let Some((_, _, pairs)) = &base {
            for (k, v) in pairs {
                if let Some(v) = v {
                    vars.push((k.clone(), v.clone()));
                }
            }
        }
        let own_src = own.map(|(path, pairs)| {
            let n = pairs.len();
            for (k, v) in pairs {
                let at = vars.iter().position(|(x, _)| *x == k);
                match (v, at) {
                    (Some(v), Some(i)) => vars[i].1 = v,
                    (Some(v), None) => vars.push((k, v)),
                    (None, Some(i)) => {
                        vars.remove(i);
                    }
                    (None, None) => {}
                }
            }
            Source {
                file: shown.clone(),
                found_at: path,
                keys: n,
            }
        });
        if own_src.is_none() {
            notes.push(format!(
                "{name}: {} has no {}; the base {}'s values are used",
                shown.display(),
                match &layout.values_path {
                    Some(p) => format!("`{p}`"),
                    None => format!("`{}`", layout.values_key),
                },
                base.as_ref()
                    .map(|(f, _, _)| f.display().to_string())
                    .unwrap_or_default()
            ));
        }
        envs.push(EnvValues {
            name: name.clone(),
            own: own_src,
            vars,
        });
    }
    if !without_file.is_empty() {
        notes.push(format!(
            "no {} in {} for {}: skipped",
            layout.files_text(),
            layout.envs_dir,
            without_file.join(", ")
        ));
    }
    if envs.is_empty() {
        let mut looked = vec![format!(
            "{}/{}",
            label,
            base_file
                .as_ref()
                .and_then(|f| f.rsplit('/').next())
                .map(String::from)
                .unwrap_or_else(|| layout.files_text())
        )];
        looked.extend(without_mapping.iter().cloned());
        if !without_file.is_empty() {
            looked.push(format!(
                "{}/<env>/{} (missing for {})",
                layout.envs_dir,
                layout.files_text(),
                without_file.join(", ")
            ));
        }
        let why = if base_file.is_none() && without_mapping.is_empty() {
            "found no values file"
        } else {
            "found no env values"
        };
        anyhow::bail!(
            "{why} in {}: looked for {} in {}; {}",
            label,
            layout.looked_for(),
            looked.join(", "),
            if without_mapping.is_empty() && !without_file.is_empty() {
                fix_hint("files")
            } else {
                fix_hint("key")
            }
        );
    }
    if !without_mapping.is_empty() {
        notes.push(format!(
            "no {} in {}: skipped",
            match &layout.values_path {
                Some(p) => format!("`{p}`"),
                None => format!("`{}`", layout.values_key),
            },
            without_mapping.join(", ")
        ));
    }
    if !envs.iter().any(|e| e.name == layout.dev_env) {
        notes.push(format!(
            "no `{}` environment (the dev one) among {}: local cannot be derived until one is named: issei settings set gitops-dev-env <name> (this project only: --dev-env <name>)",
            layout.dev_env,
            envs.iter()
                .map(|e| e.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    Ok(Read {
        dir: PathBuf::from(&label),
        base: base.map(|(file, found_at, pairs)| Source {
            file,
            found_at,
            keys: pairs.len(),
        }),
        envs,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> Layout {
        Layout::new(&GitopsConfig::default(), &LayoutOverride::default())
    }

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[test]
    fn layout_takes_the_project_s_answers_over_the_settings() {
        let cfg = GitopsConfig {
            dev_env: "dev".into(),
            ..Default::default()
        };
        let o = LayoutOverride {
            values_key: Some("envVars".into()),
            values_files: Some(vec!["v.yaml".into()]),
            ..Default::default()
        };
        let l = Layout::new(&cfg, &o);
        assert_eq!(l.values_key, "envVars");
        assert_eq!(l.values_files, vec!["v.yaml"]);
        assert_eq!(l.dev_env, "dev");
        assert_eq!(l.envs_dir, "envs");
        assert_eq!(l.values_path, None);
        assert_eq!(l.qa_env, None);
        assert_eq!(l.prod_env.as_deref(), Some("prod"));
        let merged = o.merged(&LayoutOverride {
            values_key: Some("other".into()),
            ..Default::default()
        });
        assert_eq!(merged.values_key.as_deref(), Some("other"));
        assert_eq!(merged.values_files, Some(vec!["v.yaml".into()]));
    }

    #[test]
    fn base_then_each_env_over_it_with_null_unsetting() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        write(
            d,
            "values.yaml",
            "svc:\n  environmentVars:\n    SHARED: base\n    GONE: x\n",
        );
        write(
            d,
            "envs/dit/values.yaml",
            "svc:\n  config:\n    environmentVars:\n      SHARED: dit\n      GONE: null\n      OWN: '1'\n",
        );
        write(d, "envs/pac/values.yml", "other: {}\n");
        std::fs::create_dir_all(d.join("envs/empty")).unwrap();
        write(d, "values.us-east-1.yaml", "environmentVars: {NOPE: 1}\n");
        let r = read(d, &layout()).unwrap();
        assert_eq!(r.base.as_ref().unwrap().found_at, "svc.environmentVars");
        let dit = r.env("dit").unwrap();
        assert_eq!(
            dit.vars,
            vec![("SHARED".into(), "dit".into()), ("OWN".into(), "1".into())]
        );
        assert_eq!(
            dit.own.as_ref().unwrap().found_at,
            "svc.config.environmentVars"
        );
        // pac has the file without the mapping: the base alone.
        let pac = r.env("pac").unwrap();
        assert!(pac.own.is_none());
        assert_eq!(pac.vars.len(), 2);
        assert!(r.env("empty").is_none());
        assert!(
            r.notes.iter().any(|n| n.contains("for empty: skipped")),
            "{:?}",
            r.notes
        );
        assert!(!r.all_keys().contains("NOPE"), "region files are ignored");
    }

    #[test]
    fn nothing_found_says_what_where_and_which_setting() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        write(d, "values.yaml", "svc:\n  envVars:\n    A: 1\n");
        write(d, "envs/dit/values.yaml", "svc:\n  envVars:\n    A: 2\n");
        let e = read(d, &layout()).unwrap_err().to_string();
        assert_eq!(
            e,
            format!(
                "found no env values in {0}: looked for a mapping named `environmentVars` (any case, at any depth; setting gitops-values-key) in {0}/values.yaml, envs/dit/values.yaml; if the values sit under another name, set it: issei settings set gitops-values-key <name> (this project only: --values-key <name>); to name the exact place: issei settings set gitops-values-path <a.b.c> (--values-path <a.b.c>)",
                d.display()
            )
        );
        // The override is the one-line fix.
        let l = Layout::new(
            &GitopsConfig::default(),
            &LayoutOverride {
                values_key: Some("ENVVARS".into()),
                ..Default::default()
            },
        );
        let r = read(d, &l).unwrap();
        assert_eq!(r.env("dit").unwrap().vars, vec![("A".into(), "2".into())]);
        // So is a full path.
        let l = Layout::new(
            &GitopsConfig::default(),
            &LayoutOverride {
                values_path: Some("svc.envVars".into()),
                ..Default::default()
            },
        );
        assert_eq!(read(d, &l).unwrap().env("dit").unwrap().vars[0].1, "2");
    }

    #[test]
    fn a_missing_envs_folder_or_values_file_names_its_setting() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        write(d, "values.yaml", "environmentVars:\n  A: 1\n");
        let e = read(d, &layout()).unwrap_err().to_string();
        assert!(
            e.starts_with(&format!("no `envs` folder in {}", d.display())),
            "{e}"
        );
        assert!(e.contains("gitops-envs-folder"), "{e}");
        write(
            d,
            "environments/dit/vals.yaml",
            "environmentVars:\n  A: 2\n",
        );
        let mut cfg = GitopsConfig {
            envs_dir: "environments".into(),
            ..Default::default()
        };
        let l = Layout::new(&cfg, &LayoutOverride::default());
        // No base values and the env folder has no values file: the env
        // is skipped and that is said.
        std::fs::remove_file(d.join("values.yaml")).unwrap();
        let e = read(d, &l).unwrap_err().to_string();
        assert!(e.contains("missing for dit"), "{e}");
        assert!(e.contains("gitops-values-files"), "{e}");
        cfg.values_files = vec!["vals.yaml".into()];
        let l = Layout::new(&cfg, &LayoutOverride::default());
        assert_eq!(read(d, &l).unwrap().env("dit").unwrap().vars[0].1, "2");
    }

    #[test]
    fn two_mappings_in_one_file_ask_for_a_path() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        write(
            d,
            "envs/dit/values.yaml",
            "a:\n  environmentVars:\n    X: 1\nb:\n  environmentVars:\n    X: 2\n",
        );
        let e = read(d, &layout()).unwrap_err().to_string();
        assert!(
            e.contains("is found 2 times (a.environmentVars, b.environmentVars)"),
            "{e}"
        );
        assert!(e.contains("gitops-values-path"), "{e}");
        let l = Layout::new(
            &GitopsConfig::default(),
            &LayoutOverride {
                values_path: Some("b.environmentVars".into()),
                ..Default::default()
            },
        );
        assert_eq!(read(d, &l).unwrap().env("dit").unwrap().vars[0].1, "2");
    }

    #[test]
    fn no_dev_env_is_a_note_naming_the_setting() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        write(d, "envs/qa1/values.yaml", "environmentVars:\n  A: 1\n");
        let r = read(d, &layout()).unwrap();
        assert!(
            r.notes
                .iter()
                .any(|n| n.contains("no `dit` environment") && n.contains("gitops-dev-env")),
            "{:?}",
            r.notes
        );
    }
}
