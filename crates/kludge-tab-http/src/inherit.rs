//! Inheritance: a collection and each folder carry auth, headers and
//! vars their requests inherit.
//!
//! Resolution, outermost first (later wins):
//!
//! - **vars** (`{{KEY}}`): collection vars < folder vars (outer to
//!   inner) < the `shared` profile < the active profile (`http` over
//!   `env` within each profile; `HttpTab::merged_vars_map`).
//! - **headers**: collection < folder (outer to inner) < the request; by
//!   name, any case; only enabled rows with a name count, and an
//!   enabled request header of the same name replaces the inherited one.
//! - **auth**: the request's own unless it is `Inherit`; then the
//!   innermost folder that sets one, else the collection's, else none.
//!
//! The request pane draws what is inherited dimmed, `(from <folder>)`.
//! `e` on a collection or folder row in the tree edits its settings as
//! `.bru` text (`auth` / `auth:<mode>`, `headers`, `vars:pre-request`),
//! the same blocks Bruno's `collection.bru` / `folder.bru` use.

use serde::{Deserialize, Serialize};

use crate::{Auth, AuthKind, Collection, HttpTab, KvPair, StatusKind};

/// What a folder passes down to the requests inside it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct FolderSettings {
    #[serde(default, skip_serializing_if = "Auth::is_unset")]
    pub auth: Auth,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<KvPair>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vars: Vec<KvPair>,
    /// `script:pre-request` (JavaScript), run around each request inside
    /// (`scripts.rs` has the order).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pre_script: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub post_script: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tests: String,
}

impl FolderSettings {
    /// Nothing to pass down.
    pub fn is_empty(&self) -> bool {
        self.auth.is_unset()
            && self.headers.is_empty()
            && self.vars.is_empty()
            && self.pre_script.trim().is_empty()
            && self.post_script.trim().is_empty()
            && self.tests.trim().is_empty()
    }
}

/// One level's scripts: `(label, pre, post, tests)`.
pub(crate) type ScriptLayer<'a> = (String, &'a str, &'a str, &'a str);

/// The collection's scripts, then each folder's from the outermost down
/// to `folder` (labels `collection` / `folder <path>`).
pub(crate) fn script_layers<'a>(c: &'a Collection, folder: &str) -> Vec<ScriptLayer<'a>> {
    let mut out: Vec<ScriptLayer<'a>> = vec![(
        "collection".to_string(),
        c.pre_script.as_str(),
        c.post_script.as_str(),
        c.tests.as_str(),
    )];
    let mut acc = String::new();
    for seg in folder.split('/').filter(|s| !s.is_empty()) {
        if !acc.is_empty() {
            acc.push('/');
        }
        acc.push_str(seg);
        if let Some(f) = c.folder_settings.get(&acc) {
            out.push((
                format!("folder {acc}"),
                f.pre_script.as_str(),
                f.post_script.as_str(),
                f.tests.as_str(),
            ));
        }
    }
    out
}

/// One level: its label (`(from <label>)`), auth, headers, vars.
struct Layer<'a> {
    label: String,
    auth: &'a Auth,
    headers: &'a [KvPair],
    vars: &'a [KvPair],
}

/// The collection, then each folder from the outermost down to `folder`.
fn layers<'a>(c: &'a Collection, folder: &str) -> Vec<Layer<'a>> {
    let mut out = vec![Layer {
        label: c.name.clone(),
        auth: &c.auth,
        headers: &c.headers,
        vars: &c.vars,
    }];
    let mut acc = String::new();
    for seg in folder.split('/').filter(|s| !s.is_empty()) {
        if !acc.is_empty() {
            acc.push('/');
        }
        acc.push_str(seg);
        if let Some(f) = c.folder_settings.get(&acc) {
            out.push(Layer {
                label: acc.clone(),
                auth: &f.auth,
                headers: &f.headers,
                vars: &f.vars,
            });
        }
    }
    out
}

/// The auth a request in `folder` inherits, and where from.
pub(crate) fn auth_for(c: &Collection, folder: &str) -> Option<(Auth, String)> {
    layers(c, folder)
        .into_iter()
        .rev()
        .find(|l| !l.auth.is_unset())
        .map(|l| (l.auth.clone(), l.label))
}

/// Where an inheriting request's auth comes from: `Some("")` the
/// collection, `Some(path)` a folder, `None` nowhere.
pub(crate) fn auth_origin(c: &Collection, folder: &str) -> Option<String> {
    let mut acc = String::new();
    let mut found: Option<String> = (!c.auth.is_unset()).then(String::new);
    for seg in folder.split('/').filter(|s| !s.is_empty()) {
        if !acc.is_empty() {
            acc.push('/');
        }
        acc.push_str(seg);
        if c.folder_settings
            .get(&acc)
            .is_some_and(|f| !f.auth.is_unset())
        {
            found = Some(acc.clone());
        }
    }
    found
}

/// The headers a request in `folder` inherits (inner overriding outer),
/// each with where it comes from.
pub(crate) fn headers_for(c: &Collection, folder: &str) -> Vec<(KvPair, String)> {
    let mut out: Vec<(KvPair, String)> = Vec::new();
    for l in layers(c, folder) {
        for h in l.headers.iter().filter(|h| h.enabled && !h.key.is_empty()) {
            out.retain(|(o, _)| !o.key.eq_ignore_ascii_case(&h.key));
            out.push((h.clone(), l.label.clone()));
        }
    }
    out
}

/// The vars a request in `folder` inherits, lowest first (insert in
/// order: later wins).
pub(crate) fn vars_for(c: &Collection, folder: &str) -> Vec<(String, String)> {
    layers(c, folder)
        .into_iter()
        .flat_map(|l| {
            l.vars
                .iter()
                .filter(|p| p.enabled && !p.key.is_empty())
                .map(|p| (p.key.clone(), p.value.clone()))
        })
        .collect()
}

/// Inherited headers the request doesn't set itself (an enabled header
/// of the same name), with their source.
pub(crate) fn unshadowed_headers(
    c: &Collection,
    folder: &str,
    own: &[KvPair],
) -> Vec<(KvPair, String)> {
    headers_for(c, folder)
        .into_iter()
        .filter(|(h, _)| {
            !own.iter()
                .any(|o| o.enabled && o.key.eq_ignore_ascii_case(&h.key))
        })
        .collect()
}

/// What a send puts on the wire for a request in `folder`: the inherited
/// headers it doesn't set, then its own; its auth unless `Inherit`.
pub(crate) fn effective(
    c: Option<&Collection>,
    folder: &str,
    own_headers: &[KvPair],
    own_auth: &Auth,
) -> (Vec<KvPair>, Auth) {
    let Some(c) = c else {
        let auth = if own_auth.kind == AuthKind::Inherit {
            Auth::default()
        } else {
            own_auth.clone()
        };
        return (own_headers.to_vec(), auth);
    };
    let mut headers: Vec<KvPair> = unshadowed_headers(c, folder, own_headers)
        .into_iter()
        .map(|(h, _)| h)
        .collect();
    headers.extend(own_headers.iter().cloned());
    let auth = if own_auth.kind == AuthKind::Inherit {
        auth_for(c, folder).map(|(a, _)| a).unwrap_or_default()
    } else {
        own_auth.clone()
    };
    (headers, auth)
}

/// A collection's own settings as a [`FolderSettings`] (its `.bru` text,
/// the tree's `e`).
pub(crate) fn collection_settings(c: &Collection) -> FolderSettings {
    FolderSettings {
        auth: c.auth.clone(),
        headers: c.headers.clone(),
        vars: c.vars.clone(),
        pre_script: c.pre_script.clone(),
        post_script: c.post_script.clone(),
        tests: c.tests.clone(),
    }
}

/// Which collection / folder the tree's `e` is editing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SettingsFor {
    pub col: String,
    /// `""` = the collection itself.
    pub folder: String,
}

impl HttpTab {
    /// The live request's collection and folder (none for an unsaved tab).
    pub(crate) fn current_place(&self) -> Option<(usize, String)> {
        match self.current? {
            crate::SidebarRef::Request { col, req } => {
                let f = self.collections.get(col)?.requests.get(req)?.folder.clone();
                Some((col, f))
            }
            crate::SidebarRef::Collection { col } => Some((col, String::new())),
        }
    }

    /// `(inherited auth, from)` for the live request, when it inherits.
    pub(crate) fn live_inherited_auth(&self) -> Option<(Auth, String)> {
        let (col, folder) = self.current_place()?;
        auth_for(self.collections.get(col)?, &folder)
    }

    /// Inherited headers the live request doesn't override.
    pub(crate) fn live_inherited_headers(&self) -> Vec<(KvPair, String)> {
        match self.current_place() {
            Some((col, folder)) => self
                .collections
                .get(col)
                .map(|c| unshadowed_headers(c, &folder, &self.headers))
                .unwrap_or_default(),
            None => Vec::new(),
        }
    }

    /// `e` on a collection / folder row: its settings in the vim buffer.
    pub(crate) fn start_settings_edit(&mut self) {
        let (col, folder) = match self.cursor_row() {
            Some(crate::SidebarRow::Collection { col }) => (col, String::new()),
            Some(crate::SidebarRow::Folder { col, folder }) => {
                let Some(f) = self
                    .collections
                    .get(col)
                    .and_then(|c| c.folders.get(folder))
                else {
                    return;
                };
                (col, f.clone())
            }
            _ => {
                self.set_status(
                    "e edits a collection's or folder's inherited settings: put the cursor on one"
                        .into(),
                    StatusKind::Info,
                );
                return;
            }
        };
        let c = &self.collections[col];
        let set = if folder.is_empty() {
            collection_settings(c)
        } else {
            c.folder_settings.get(&folder).cloned().unwrap_or_default()
        };
        let what = if folder.is_empty() {
            format!("collection {}", c.name)
        } else {
            format!("folder {folder} in {}", c.name)
        };
        let text = format!(
            "# {what}: what its requests inherit (a request's Auth set to\n\
             # Inherit uses this auth; its own headers win by name).\n\
             # auth mode: none | bearer | basic | apikey\n\n{}\n",
            crate::import::bruno::settings_text(&set)
        );
        let target = SettingsFor {
            col: c.name.clone(),
            folder,
        };
        self.open_settings_editor(target, text);
    }

    /// `:w` in the settings editor: parse and save. Returns the status.
    pub(crate) fn apply_settings_text(
        &mut self,
        target: &SettingsFor,
        text: &str,
    ) -> Result<String, String> {
        let body: String = text
            .lines()
            // A comment is a `#` at column 0 (block text is indented, so a
            // script's own `#` lines stay).
            .filter(|l| !l.starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n");
        let (set, notes) = crate::import::bruno::parse_settings(&body);
        if let Some(n) = notes.first() {
            return Err(format!("not saved: {n}"));
        }
        let Some(col) = self.collections.iter().position(|c| c.name == target.col) else {
            return Err(format!("collection {} is gone", target.col));
        };
        let c = &mut self.collections[col];
        if target.folder.is_empty() {
            c.auth = set.auth;
            c.headers = set.headers;
            c.vars = set.vars;
            c.pre_script = set.pre_script;
            c.post_script = set.post_script;
            c.tests = set.tests;
        } else if set.is_empty() {
            c.folder_settings.remove(&target.folder);
        } else {
            c.folder_settings.insert(target.folder.clone(), set);
        }
        self.save_collection(col)?;
        self.sync_coll_vars();
        Ok(if target.folder.is_empty() {
            format!("saved {}'s inherited settings", target.col)
        } else {
            format!(
                "saved {}/{}'s inherited settings",
                target.col, target.folder
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::kv;

    fn coll() -> Collection {
        let mut c = Collection {
            name: "api".into(),
            ..Collection::default()
        };
        c.auth.kind = AuthKind::Bearer;
        c.auth.bearer_token = "{{tok}}".into();
        c.headers = vec![kv("X-Team", "core", true), kv("X-Off", "no", false)];
        c.vars = vec![kv("base", "c", true), kv("a", "c", true)];
        c.folder_settings.insert(
            "users".into(),
            FolderSettings {
                auth: Auth::default(),
                headers: vec![kv("x-team", "users", true), kv("X-Folder", "u", true)],
                vars: vec![kv("a", "users", true)],
                ..FolderSettings::default()
            },
        );
        let mut basic = Auth {
            kind: AuthKind::Basic,
            ..Auth::default()
        };
        basic.basic_username = "ada".into();
        c.folder_settings.insert(
            "users/admin".into(),
            FolderSettings {
                auth: basic,
                ..FolderSettings::default()
            },
        );
        c
    }

    #[test]
    fn inner_levels_win_and_the_request_wins_over_all() {
        let c = coll();
        // Auth: the innermost folder that sets one.
        assert_eq!(auth_for(&c, "users").unwrap().1, "api");
        let (a, from) = auth_for(&c, "users/admin").unwrap();
        assert_eq!((a.kind, from.as_str()), (AuthKind::Basic, "users/admin"));
        // Headers: by name, any case; disabled ones are not inherited.
        let h: Vec<(String, String, String)> = headers_for(&c, "users/admin")
            .into_iter()
            .map(|(h, f)| (h.key, h.value, f))
            .collect();
        assert_eq!(
            h,
            vec![
                ("x-team".into(), "users".into(), "users".into()),
                ("X-Folder".into(), "u".into(), "users".into()),
            ]
        );
        // Vars lowest first.
        assert_eq!(
            vars_for(&c, "users"),
            vec![
                ("base".to_string(), "c".to_string()),
                ("a".to_string(), "c".to_string()),
                ("a".to_string(), "users".to_string())
            ]
        );
        // A request's own header and auth.
        let own = vec![kv("X-Folder", "mine", true), kv("X-Team", "off", false)];
        let inherit = Auth {
            kind: AuthKind::Inherit,
            ..Auth::default()
        };
        let (headers, auth) = effective(Some(&c), "users", &own, &inherit);
        let keys: Vec<(&str, &str)> = headers
            .iter()
            .map(|h| (h.key.as_str(), h.value.as_str()))
            .collect();
        assert_eq!(
            keys,
            vec![("x-team", "users"), ("X-Folder", "mine"), ("X-Team", "off")]
        );
        assert_eq!(auth.kind, AuthKind::Bearer);
        let none = Auth::default();
        assert_eq!(
            effective(Some(&c), "users", &own, &none).1.kind,
            AuthKind::None
        );
        assert_eq!(effective(None, "", &own, &inherit).1.kind, AuthKind::None);
    }

    #[test]
    fn settings_text_round_trips() {
        let c = coll();
        let set = FolderSettings {
            auth: c.auth.clone(),
            headers: c.headers.clone(),
            vars: c.vars.clone(),
            pre_script: "bru.setVar(\"a\", 1);\n#x".into(),
            tests: "test(\"ok\", () => {});".into(),
            ..FolderSettings::default()
        };
        let text = crate::import::bruno::settings_text(&set);
        assert!(text.contains("auth {\n  mode: bearer\n}"), "{text}");
        let (back, notes) = crate::import::bruno::parse_settings(&text);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(back, set);
        let (_, notes) = crate::import::bruno::parse_settings("auth {\n  mode: digest\n}\n");
        assert_eq!(
            notes,
            vec!["[bru] auth mode `digest` not imported".to_string()]
        );
    }
}
