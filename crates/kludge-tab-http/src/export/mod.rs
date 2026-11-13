//! Collection export (`X` in the tree): a picker of the format, then the
//! path. A Bruno folder (`import::bruno::export_folder`, a new directory),
//! a Postman v2.1 collection (`postman.rs`), an OpenAPI 3 document
//! (`openapi.rs`), both JSON files, or a hurl file (`hurl.rs`, from the
//! collection's send jobs: `{{KEY}}` kept, no profile value). Written on a
//! `kludge-http-tree` thread, never over an existing file, relative to the
//! session's directory.
//!
//! Since 8.1 the Postman file is written from the safe copy (`safe.rs`:
//! no secret value, the collection's entries as `_kludge` examples), as is
//! `kludge http export` ([`export_collection_headless`], Postman, the
//! curl script of `curl_sh.rs` or the hurl file of `hurl_safe.rs`).

pub mod curl_sh;
pub(crate) mod hurl;
pub mod hurl_safe;
pub mod openapi;
pub mod postman;
pub mod safe;

use std::collections::BTreeMap;
use std::path::Path;

use kludge_tab_api::Form;

use crate::popup::{FormKind, PickKind, Popup};
use crate::tree::TreeIo;
use crate::{Collection, HttpTab, StatusKind};

/// An export format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Bruno,
    Postman,
    OpenApi,
    Hurl,
}

impl Format {
    /// In picker order.
    pub const ALL: [Format; 4] = [
        Format::Bruno,
        Format::Postman,
        Format::OpenApi,
        Format::Hurl,
    ];

    /// The picker's row.
    pub fn label(self) -> &'static str {
        match self {
            Format::Bruno => "Bruno folder (a new directory of .bru files)",
            Format::Postman => "Postman v2.1 collection (.json)",
            Format::OpenApi => "OpenAPI 3 document (.json)",
            Format::Hurl => "hurl file (.hurl, {{KEY}} kept, no profile values)",
        }
    }

    /// The path the form starts with for collection `name`.
    pub fn default_path(self, name: &str) -> String {
        let stem: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        match self {
            Format::Bruno => name.to_string(),
            Format::Postman => format!("{stem}.postman_collection.json"),
            Format::OpenApi => format!("{stem}.openapi.json"),
            Format::Hurl => format!("{stem}.hurl"),
        }
    }
}

/// `c` as a Postman / OpenAPI file at `path` (refused when it exists).
/// Returns the number of requests written. Hurl is written from the tab's
/// send jobs (`HttpTab::hurl_of`, then [`write_new`]), not from here.
pub fn write_file(c: &Collection, format: Format, path: &Path) -> Result<usize, String> {
    let text = match format {
        // 8.1: the safe copy, never a literal credential.
        Format::Postman => {
            let s = safe::safe(c, &[], &[]);
            postman::export_with(&s.with_profile_vars(), &s.entries)
        }
        Format::OpenApi => openapi::export(c),
        Format::Bruno => return crate::import::bruno::export_folder(c, path),
        Format::Hurl => return Err("hurl is written from the tab's send jobs".into()),
    };
    write_new(path, &text)?;
    Ok(c.requests
        .iter()
        .filter(|r| format != Format::OpenApi || !r.method.eq_ignore_ascii_case("WS"))
        .count())
}

/// `text` as a new file at `path` (`create_new`: refused when it exists).
pub fn write_new(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    f.write_all(text.as_bytes())
        .map_err(|e| format!("{}: {e}", path.display()))
}

impl HttpTab {
    /// `X` in the tree: the format picker.
    pub(crate) fn start_export(&mut self) {
        let Some(col) = self.cursor_collection() else {
            self.set_status(
                "X exports a collection: put the cursor in one".into(),
                StatusKind::Info,
            );
            return;
        };
        let name = self.collections[col].name.clone();
        self.popup = Some(Popup::pick(
            format!("export {name} as"),
            Format::ALL.iter().map(|f| f.label().to_string()).collect(),
            PickKind::Export(col),
        ));
    }

    /// The format picked: the path form (Bruno's is the tree's own).
    pub(crate) fn ask_export_path(&mut self, col: usize, pick: usize) {
        let format = Format::ALL[pick.min(Format::ALL.len() - 1)];
        let Some(name) = self.collections.get(col).map(|c| c.name.clone()) else {
            return;
        };
        if format == Format::Bruno {
            self.start_bruno_export(col);
            return;
        }
        let form = Form::new(format!("export {name} as {}", format.label()), "export")
            .field("path", &format.default_path(&name));
        self.popup = Some(Popup::Form {
            form,
            kind: FormKind::Export { col, format },
        });
    }

    /// The Postman / OpenAPI / hurl path form's Enter: write it off the key
    /// path. Hurl's text is built here, from the collection's send jobs
    /// (`hurl_of`, the runner's `job_for`: `{{KEY}}` kept, no profile value).
    pub(crate) fn submit_export(
        &mut self,
        form: &Form,
        col: usize,
        format: Format,
    ) -> Result<(), String> {
        let path = self.resolve_path(form.value(0).trim())?;
        if path.exists() {
            return Err(format!(
                "{} exists (export writes a new file)",
                path.display()
            ));
        }
        let c = self
            .collections
            .get(col)
            .cloned()
            .ok_or("the collection is gone")?;
        if format == Format::Postman {
            // 8.1: the safe copy (no secret value), with the collection's
            // entries and the profile's vars it reads.
            let s = self.safe_of(col);
            let n = s
                .collection
                .requests
                .iter()
                .filter(|r| !r.method.eq_ignore_ascii_case("WS"))
                .count();
            let text = postman::export_with(&s.with_profile_vars(), &s.entries);
            let omitted = s.secrets_omitted.len();
            self.spawn_tree_job(move || TreeIo::Exported {
                result: write_new(&path, &text).map(|()| n),
                path,
                warnings: if omitted > 0 {
                    vec![format!("{omitted} secret value(s) left out")]
                } else {
                    Vec::new()
                },
            });
            return Ok(());
        }
        if format == Format::Hurl {
            let picks: Vec<(usize, usize)> = crate::runner::requests_in_order(&c, "")
                .into_iter()
                .map(|i| (col, i))
                .collect();
            if picks.is_empty() {
                return Err(format!("no requests in {}", c.name));
            }
            let (hurl, jobs) = self.hurl_of(&c.name, &picks);
            let n = jobs
                .iter()
                .filter(|j| !j.state.method.eq_ignore_ascii_case("WS"))
                .count();
            self.spawn_tree_job(move || TreeIo::Exported {
                result: write_new(&path, &hurl.text).map(|()| n),
                path,
                warnings: hurl.warnings,
            });
            return Ok(());
        }
        self.spawn_tree_job(move || TreeIo::Exported {
            result: write_file(&c, format, &path),
            path,
            warnings: Vec::new(),
        });
        Ok(())
    }
}

impl HttpTab {
    /// The safe copy of collection `col` (`safe::safe`): its entries and
    /// this tab's HTTP profile's vars (`shared` under it, `env` then
    /// `http` part each).
    pub(crate) fn safe_of(&self, col: usize) -> safe::Safe {
        let Some(c) = self.collections.get(col) else {
            return safe::Safe::default();
        };
        let entries = crate::entries::load_for(&*self.kv, &c.name);
        safe::safe(c, &entries, &self.profile_var_list())
    }

    /// The active HTTP profile's vars with their secret flags, later
    /// winning by key (the `{{KEY}}` order).
    fn profile_var_list(&self) -> Vec<safe::ProfileVar> {
        let mut by_key: BTreeMap<String, safe::ProfileVar> = BTreeMap::new();
        let mut add = |e: &crate::Env| {
            for v in e
                .env
                .iter()
                .chain(e.http.iter())
                .filter(|v| !v.key.is_empty() && !v.placeholder)
            {
                by_key.insert(
                    v.key.clone(),
                    safe::ProfileVar {
                        key: v.key.clone(),
                        value: v.value.clone(),
                        secret: v.secret,
                    },
                );
            }
        };
        if self.env_active != kludge_storage::SHARED_PROFILE
            && let Some(s) = self
                .envs
                .iter()
                .find(|e| e.name == kludge_storage::SHARED_PROFILE)
        {
            add(s);
        }
        if let Some(e) = self.active_env.and_then(|i| self.envs.get(i)) {
            add(e);
        }
        by_key.into_values().collect()
    }
}

/// `kludge http export`'s format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollectionFormat {
    Postman,
    Curl,
    Hurl,
}

impl CollectionFormat {
    /// Every format, in `--format`'s order.
    pub const ALL: [CollectionFormat; 3] = [Self::Postman, Self::Curl, Self::Hurl];

    /// `postman` / `curl` / `hurl`.
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        Self::ALL
            .into_iter()
            .find(|f| f.name().eq_ignore_ascii_case(s))
    }

    /// The name `--format` takes.
    pub fn name(self) -> &'static str {
        match self {
            Self::Postman => "postman",
            Self::Curl => "curl",
            Self::Hurl => "hurl",
        }
    }
}

/// `now` (Unix seconds) as `YYYY-MM-DD HH:MM UTC`, an export file's date.
pub(crate) fn utc_stamp(now: i64) -> String {
    let (days, rem) = (now.div_euclid(86_400), now.rem_euclid(86_400));
    let (y, m, d) = kludge_sigv4::civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02} UTC",
        rem / 3600,
        rem % 3600 / 60
    )
}

/// A collection exported (`kludge http export`): the text and the
/// counts and names `--json` prints.
#[derive(Clone, Debug)]
pub struct CollectionExport {
    pub text: String,
    /// The collection's name as stored.
    pub collection: String,
    pub requests: usize,
    pub folders: usize,
    /// Entries written (each once, however many requests it applies to).
    pub entries: usize,
    /// Every variable name the file reads or defines (sorted, unique).
    pub vars: Vec<String>,
    /// The names whose value was left out (sorted, unique).
    pub secrets_omitted: Vec<String>,
}

/// Collection `name` (exact, then any case) as `format`, from its safe
/// copy with `req`'s profile; nothing is written. An unknown collection
/// names the ones there are.
pub fn export_collection_headless(
    kv: std::sync::Arc<dyn kludge_storage::KvStore>,
    rt: tokio::runtime::Handle,
    req: &crate::HeadlessReq,
    name: &str,
    format: CollectionFormat,
) -> Result<CollectionExport, String> {
    let mut tab = crate::headless::open_tab(kv, rt, req)?;
    let want = name.trim();
    let col = tab
        .collections
        .iter()
        .position(|c| c.name == want)
        .or_else(|| {
            tab.collections
                .iter()
                .position(|c| c.name.eq_ignore_ascii_case(want))
        })
        .ok_or_else(|| {
            let names: Vec<&str> = tab.collections.iter().map(|c| c.name.as_str()).collect();
            format!("no collection `{want}` (there are: {})", names.join(", "))
        })?;
    let s = tab.safe_of(col);
    let c = &s.collection;
    let requests = c
        .requests
        .iter()
        .filter(|r| !r.method.eq_ignore_ascii_case("WS"))
        .count();
    let entries = s
        .entries
        .iter()
        .filter(|e| {
            c.requests.iter().any(|r| {
                !r.method.eq_ignore_ascii_case("WS")
                    && e.applies_to(
                        r,
                        &format!("{}/{}", c.name, crate::headless::request_rel(r)),
                    )
            })
        })
        .count();
    let (text, vars, secrets_omitted) = match format {
        CollectionFormat::Postman => (
            postman::export_with(&s.with_profile_vars(), &s.entries),
            s.vars().into_iter().collect(),
            s.secrets_omitted.iter().cloned().collect(),
        ),
        CollectionFormat::Curl => {
            let script = curl_sh::write(&s, crate::now_secs());
            (
                script.text,
                script.vars.into_iter().collect(),
                script.secrets_omitted.into_iter().collect(),
            )
        }
        CollectionFormat::Hurl => {
            // The jobs are built from the safe copy: this tab is the
            // export's own, so the stored collection is swapped out.
            tab.collections[col] = s.collection.clone();
            let h = tab.hurl_export(col, &s, crate::now_secs());
            (
                h.text,
                h.vars.into_iter().collect(),
                h.secrets_omitted.into_iter().collect(),
            )
        }
    };
    Ok(CollectionExport {
        text,
        collection: c.name.clone(),
        requests,
        folders: c.folders.len(),
        entries,
        vars,
        secrets_omitted,
    })
}

/// The auth a request goes out with: its own unless `Inherit`, then the
/// innermost folder's, else the collection's.
pub(crate) fn effective_auth(c: &Collection, r: &crate::SavedRequest) -> crate::Auth {
    if r.auth.kind != crate::AuthKind::Inherit {
        return r.auth.clone();
    }
    crate::inherit::auth_for(c, &r.folder)
        .map(|(a, _)| a)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
