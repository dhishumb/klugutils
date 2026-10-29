//! Collection export (`X` in the tree): a picker of the format, then the
//! path. A Bruno folder (`import::bruno::export_folder`, a new directory),
//! a Postman v2.1 collection (`postman.rs`), an OpenAPI 3 document
//! (`openapi.rs`), both JSON files, or a hurl file (`hurl.rs`, from the
//! collection's send jobs: `{{KEY}}` kept, no profile value). Written on a
//! `kludge-http-tree` thread, never over an existing file, relative to the
//! session's directory.

pub(crate) mod hurl;
pub mod openapi;
pub mod postman;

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
        Format::Postman => postman::export(c),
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
