//! `Tab::open_target` for the HTTP tab: what a new session opened by
//! `kludge --tab http --request <path> [--profile <p>]` (`kl http open
//! <path>`) asks for (`ClientMsg::OpenTab`'s targets, in order).
//!
//! - `pin:<p>` ([`kludge_tab_api::TARGET_PIN`]): pin the HTTP profile, as
//!   the palette's "Set HTTP profile..." does - when the store has that
//!   profile; else the status line says so and nothing is pinned.
//! - `request:<path>` ([`kludge_tab_api::TARGET_REQUEST`]): the request
//!   `http show <path>` resolves (`request_of_path`) selected in the tree
//!   and opened in its request tab, as `Enter` on it does; a miss is the
//!   status line with `http show`'s candidate text.
//!
//! Nothing is sent or saved. The notes of one open join on the status
//! line (`a | b`) until the next key.

use kludge_tab_api::{TARGET_PIN, TARGET_REQUEST};

use crate::profiles::SideView;
use crate::{HttpTab, Pane, SidebarRef, StatusKind};

impl HttpTab {
    /// Open `target` (`pin:<p>` / `request:<path>`); anything else is
    /// ignored.
    pub(crate) fn open_by_target(&mut self, target: &str) {
        if let Some(name) = target.strip_prefix(TARGET_PIN) {
            self.open_pin(name);
        } else if let Some(path) = target.strip_prefix(TARGET_REQUEST) {
            self.open_request_path(path);
        }
    }

    /// `pin:<name>`: pin it when the store has it.
    fn open_pin(&mut self, name: &str) {
        let name = kludge_storage::normalize_profile_name(name);
        match self.env_store.list() {
            Ok(names) if names.contains(&name) => {
                self.set_http_profile(Some(name.clone()));
                self.note_open(
                    format!("http:{name} for {{{{KEY}}}} here"),
                    StatusKind::Info,
                );
            }
            Ok(names) => self.note_open(
                format!(
                    "open: {} - nothing pinned",
                    crate::runner::no_profile(&name, &names)
                ),
                StatusKind::Error,
            ),
            Err(e) => self.note_open(
                format!("open: profiles: {e} - nothing pinned"),
                StatusKind::Error,
            ),
        }
    }

    /// `request:<path>`: select it in the tree and open it in its tab.
    fn open_request_path(&mut self, path: &str) {
        let (col, req) = match self.request_of_path(path) {
            Ok(found) => found,
            Err(e) => return self.note_open(format!("open: {e}"), StatusKind::Error),
        };
        // `open_request_tab` writes its own status: keep this open's notes.
        let prior = if self.open_note {
            self.status.clone()
        } else {
            None
        };
        self.side_view = SideView::Collections;
        self.providers.cursor = None;
        self.flows.cursor = None;
        self.focused = Pane::Sidebar;
        self.edit_target = None;
        self.select_req(col, req);
        self.open_request_tab(col, req);
        let opened = self.current == Some(SidebarRef::Request { col, req });
        let refused = self.status.clone().filter(|_| !opened);
        self.status = prior;
        self.open_note = self.status.is_some();
        match refused {
            Some((why, _)) => self.note_open(format!("open: {why}"), StatusKind::Error),
            None => {
                let c = &self.collections[col];
                let label = format!(
                    "{}/{}",
                    c.name,
                    crate::headless::request_rel(&c.requests[req])
                );
                self.note_open(format!("opened {label}"), StatusKind::Info);
            }
        }
    }

    /// Put `msg` on the status line, after what an earlier target of the
    /// same open wrote there (an error wins the colour).
    fn note_open(&mut self, msg: String, kind: StatusKind) {
        let (msg, kind) = match (&self.status, self.open_note) {
            (Some((prev, pk)), true) => {
                let worse = if *pk == StatusKind::Error || kind == StatusKind::Error {
                    StatusKind::Error
                } else {
                    StatusKind::Info
                };
                (format!("{prev} | {msg}"), worse)
            }
            _ => (msg, kind),
        };
        self.set_status(msg, kind);
        self.open_note = true;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use kludge_storage::{EnvStore, KvStore};
    use kludge_tab_api::{SessionCtx, Tab};

    use crate::test_support::{MemKv, net_rt, press};
    use crate::{HttpTab, Pane, SidebarRef, StatusKind};

    /// Profiles seeded (`local`, `dev`, `qa`, ...); collection `api` with
    /// `ping` at the root and `users/list`, `users/POST /v1/items` (a
    /// name holding a `/`).
    fn store() -> Arc<dyn KvStore> {
        let kv: Arc<dyn KvStore> = Arc::new(MemKv::default());
        EnvStore::new(kv.clone()).seed_defaults().unwrap();
        let mut c = crate::Collection {
            name: "api".into(),
            folders: vec!["users".into()],
            ..crate::Collection::default()
        };
        for (folder, name, method) in [
            ("", "ping", "GET"),
            ("users", "list", "GET"),
            ("users", "POST /v1/items", "POST"),
        ] {
            let mut r = crate::import::blank_request(name, method);
            r.folder = folder.into();
            r.url = format!("https://example.invalid/{}", name.replace(' ', "_"));
            c.requests.push(r);
        }
        crate::import::save_row(&*kv, &c).unwrap();
        kv
    }

    /// A tab as the session builds it: the tree collapsed, the app
    /// profile `local`.
    fn tab(rt: &tokio::runtime::Runtime, kv: Arc<dyn KvStore>) -> HttpTab {
        let mut t = HttpTab::new(kv, rt.handle().clone(), &SessionCtx::default());
        t.apply_tree_start(kludge_config::TreeStart::Collapsed);
        t.profile_changed("local");
        t
    }

    fn status(t: &HttpTab) -> (String, StatusKind) {
        t.status.clone().expect("a status line")
    }

    fn cursor_row(t: &HttpTab) -> Option<crate::SidebarRow> {
        t.tree_rows().get(t.sidebar_cursor).copied()
    }

    #[test]
    fn a_request_path_is_selected_and_opened_like_enter() {
        let rt = net_rt();
        let mut t = tab(&rt, store());
        // A name with a `/`, any case, as `http show` resolves it.
        t.open_target("request:API/users/post /v1/items");
        let want = SidebarRef::Request { col: 0, req: 2 };
        assert_eq!(t.current, Some(want));
        assert_eq!(t.url, "https://example.invalid/POST_/v1/items");
        assert_eq!(
            t.method_idx,
            crate::METHODS.iter().position(|m| *m == "POST").unwrap()
        );
        assert!(!t.dirty, "nothing edited");
        assert_eq!(t.focused, Pane::Sidebar);
        assert_eq!(
            cursor_row(&t),
            Some(crate::SidebarRow::Request { col: 0, req: 2 }),
            "the tree unfolded to it"
        );
        assert_eq!(
            status(&t),
            ("opened api/users/POST /v1/items".into(), StatusKind::Info)
        );
        // The same state `Enter` on that row gives in a fresh tab.
        let mut e = tab(&rt, store());
        e.select_req(0, 2);
        press(&mut e, crossterm::event::KeyCode::Enter);
        assert_eq!((e.current, e.url.clone()), (t.current, t.url.clone()));
        assert_eq!(e.slots.len(), t.slots.len());
        // The next key clears the open's notes.
        press(&mut t, crossterm::event::KeyCode::Char('j'));
        assert!(!t.open_note);
    }

    #[test]
    fn a_missing_request_names_the_candidates_and_opens_nothing() {
        let rt = net_rt();
        let mut t = tab(&rt, store());
        t.open_target("request:api/users/nope");
        assert_eq!(t.current, None);
        let (msg, kind) = status(&t);
        assert_eq!(kind, StatusKind::Error);
        // `http show`'s miss: the candidates in the collection.
        let shown = t.request_of_path("api/users/nope").unwrap_err();
        assert_eq!(msg, format!("open: {shown}"));
        assert!(
            msg.contains("there are: ping, users/list, users/POST /v1/items"),
            "{msg}"
        );
        t.open_target("request:nope/x");
        assert!(
            status(&t)
                .0
                .ends_with("no collection `nope/x` (there are: api)"),
            "{:?}",
            status(&t)
        );
    }

    #[test]
    fn a_profile_pins_and_an_unknown_one_says_so() {
        let rt = net_rt();
        let mut t = tab(&rt, store());
        t.open_target("pin:QA");
        assert_eq!(t.http_override.as_deref(), Some("qa"));
        assert_eq!(t.env_active, "qa");
        assert_eq!(t.profile_note().as_deref(), Some("http:qa"));
        assert_eq!(
            status(&t),
            ("http:qa for {{KEY}} here".into(), StatusKind::Info)
        );

        let mut t = tab(&rt, store());
        t.open_target("pin:nope");
        assert_eq!(t.http_override, None, "no pin");
        assert_eq!(t.env_active, "local");
        assert_eq!(t.profile_note(), None);
        let (msg, kind) = status(&t);
        assert_eq!(kind, StatusKind::Error);
        assert!(
            msg.starts_with("open: no profile `nope` (there are: "),
            "{msg}"
        );
        assert!(
            msg.contains("qa") && msg.ends_with(" - nothing pinned"),
            "{msg}"
        );
        // The request still opens, and both notes stay on the line.
        t.open_target("request:api/ping");
        assert_eq!(t.current, Some(SidebarRef::Request { col: 0, req: 0 }));
        let (both, kind) = status(&t);
        assert_eq!(kind, StatusKind::Error, "the error keeps its colour");
        assert_eq!(both, format!("{msg} | opened api/ping"));
    }

    #[test]
    fn a_pin_then_a_request_and_an_unknown_target() {
        let rt = net_rt();
        let mut t = tab(&rt, store());
        t.open_target("pin:dev");
        t.open_target("request:api/users/list");
        assert_eq!(t.http_override.as_deref(), Some("dev"));
        assert_eq!(t.current, Some(SidebarRef::Request { col: 0, req: 1 }));
        assert_eq!(
            status(&t),
            (
                "http:dev for {{KEY}} here | opened api/users/list".into(),
                StatusKind::Info
            )
        );
        // Not a target this tab knows: nothing changes.
        let before = (t.current, t.http_override.clone(), t.status.clone());
        t.open_target("profile:dev");
        assert_eq!(
            before,
            (t.current, t.http_override.clone(), t.status.clone())
        );
    }
}
