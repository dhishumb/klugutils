//! Saved logins in the shell: the save prompt after a sign-in, `:password-fill`,
//! `:password-save`, `:password-delete`, `:password-never` and `ermine://passwords`. The
//! store itself is `crate::passwords` (the OS secret store); every store call runs on a
//! thread of its own and answers on the main thread.
//!
//! The flow, and why it is safe against a page that lies:
//!
//! - `js/passwords.js` runs in Ermine's world (`world.rs`: the page sees neither it nor
//!   what it holds) and sends only `__ermine:KEY:pw:submitted`. The shell then asks every
//!   document of the pane (its own DevTools session and each cross-site frame's,
//!   `frames.rs`) for what was submitted (`__ermine_pw.take()`), and takes the origin of
//!   the document that answered from the browser process: CEF's main frame URL, or
//!   `Target.getTargetInfo` of the frame's session. The page's own `location.origin`
//!   only has to agree. A forged signal finds nothing, or the page's own form under the
//!   page's own origin.
//! - Nothing is offered in private tabs, on plain-http pages of other machines, where
//!   `passwords.save` is false, or for a site on the never list.
//! - Filling needs a key press. The shell finds the frame (the focused login field, else
//!   the page's form, else a frame's), takes that frame's origin from the browser, picks a
//!   login of exactly that origin and sends `fill` with the origin, which `passwords.js`
//!   compares with `location.origin` in the same task before it sets anything.
//! - No password is ever logged, shown, put in a console message, an RPC event or on a
//!   command line; DevTools messages carrying one are not logged.

use super::*;
use crate::passwords::{Secret, Store, store};
use ermine_core::passwords::{self as pw, Captured, Login, Never};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;

/// `passwords.js` without comments and indentation.
pub(super) fn page_js() -> &'static str {
    static JS: OnceLock<String> = OnceLock::new();
    JS.get_or_init(|| {
        include_str!("../js/passwords.js")
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n")
    })
}

/// `passwords.js` followed by `call` (a fresh document gets the script first, its signal
/// keyed as the installed one's, `world::keyed`).
fn call_js(call: &str) -> String {
    static JS: OnceLock<String> = OnceLock::new();
    let js = JS.get_or_init(|| world::keyed(page_js(), world::Source::World));
    format!("{js}\n__ermine_pw.{call}")
}

/// The commands `ermine://passwords` links may run.
pub(super) const PASSWORDS_ACTIONS: &[&str] = &["password-delete", "password-never"];

/// The longest a submitted form's navigation waits for the shell to read it.
const HOLD_MAX: Duration = Duration::from_millis(500);

/// How long the username of a username-only step waits for its password step.
const FIRST_STEP_FOR: Duration = Duration::from_secs(5 * 60);

/// The shell's password state (not a window's).
#[derive(Default)]
pub(super) struct Passwords {
    /// The saved logins (no passwords), once listed from the store.
    pub logins: Vec<Login>,
    loaded: bool,
    loading: bool,
    /// Why the last listing failed.
    error: Option<String>,
    /// Waiting for the listing.
    waiting: Vec<Waiter>,
    /// The never list, read on first use.
    never: Option<Never>,
    /// Usernames of username-only steps: (browser, origin, username, when).
    first_steps: Vec<(i32, String, String, Instant)>,
    /// Logins with a save prompt up or queued.
    asking: Vec<Login>,
    /// The missing-store message was shown this run.
    told_missing: bool,
}

/// The never list's name in the store.
const NEVER_KEY: &str = "passwords-never";

/// Run `work` with the store on a thread of its own; `then` gets its answer on the main
/// thread. A Keychain or Secret Service call may wait for an unlock dialog.
fn on_store<T: Send + 'static>(
    work: impl FnOnce(&Store) -> T + Send + 'static,
    then: impl FnOnce(&mut Shell, T) + Send + 'static,
) {
    let spawned = std::thread::Builder::new()
        .name("ermine-passwords".into())
        .spawn(move || {
            let r = work(store());
            call_on_main(move |s| then(s, r));
        });
    if let Err(e) = spawned {
        tracing::error!("passwords: no thread for the store: {e}");
    }
}

/// A document of a pane: its own session (None) or a cross-site frame's.
type PwDoc = Option<String>;

/// What `login_document` hands its caller: the pane, the document and its origin.
type DocThen = Box<dyn FnOnce(&mut Shell, Result<(i32, PwDoc, String), String>)>;

/// `login_document`'s probes: still to answer, the answers (index, document, value), the
/// caller.
type Probes = (
    usize,
    Vec<(usize, PwDoc, serde_json::Value)>,
    Option<DocThen>,
);

/// Run once the saved logins are listed.
type Waiter = Box<dyn FnOnce(&mut Shell)>;

impl Shell {
    /// The never list, kept in the encrypted store (`passwords-never` there; a file of that
    /// name before 2.0, moved in at start).
    fn never(&mut self) -> &mut Never {
        self.passwords.never.get_or_insert_with(|| {
            Never::parse(&crate::store::meta_text(NEVER_KEY).unwrap_or_default())
        })
    }

    fn save_never(&mut self) {
        let text = self.never().to_text();
        if let Err(e) = crate::store::set_meta_text(NEVER_KEY, &text) {
            tracing::error!("passwords: the never list was not saved: {e}");
        }
    }

    /// Run `then` once the saved logins are listed (at once when they are).
    fn with_logins(&mut self, then: impl FnOnce(&mut Shell) + 'static) {
        if self.passwords.loaded {
            return then(self);
        }
        self.passwords.waiting.push(Box::new(then));
        self.load_logins();
    }

    /// List the saved logins from the store (again).
    pub(super) fn load_logins(&mut self) {
        if self.passwords.loading {
            return;
        }
        self.passwords.loading = true;
        on_store(
            |st| st.list(),
            |s, r| {
                s.passwords.loading = false;
                s.passwords.loaded = true;
                match r {
                    Ok(logins) => {
                        tracing::debug!(logins = logins.len(), "passwords: listed");
                        s.passwords.logins = logins;
                        s.passwords.error = None;
                    }
                    Err(e) => {
                        tracing::warn!("passwords: listing the saved logins: {e}");
                        s.passwords.error = Some(e);
                    }
                }
                for f in std::mem::take(&mut s.passwords.waiting) {
                    f(s);
                }
                s.reload_password_pages();
                if s.core.modeman.mode == KeyMode::Command {
                    s.update_completion();
                }
            },
        );
    }

    /// Every pane showing `ermine://passwords`, in every window, shows the change.
    fn reload_password_pages(&self) {
        let is_page = |url: &str| {
            url.starts_with("ermine://passwords") || url.starts_with("qute://passwords")
        };
        let panes = self
            .tabs
            .iter()
            .chain(self.others.iter().flat_map(|w| w.tabs.iter()))
            .flat_map(|t| t.panes());
        for p in panes
            .filter(|p| is_page(&p.url))
            .filter_map(|p| p.browser.as_ref())
        {
            p.reload();
        }
    }

    /// `devtools_call` to pane `id`, in whichever window it is: an answer from the store may
    /// come back after another window became the active one.
    fn pane_call(
        &mut self,
        id: i32,
        session: Option<&str>,
        method: &str,
        params: serde_json::Value,
        callback: impl FnOnce(&mut Shell, Result<serde_json::Value, String>) + 'static,
    ) {
        self.with_browser_window(Some(id), |s| {
            s.devtools_call(id, session, method, params, callback)
        });
    }

    /// Evaluate `expression` in Ermine's world (`world.rs`) of the document of session
    /// `session` of pane `id`, in whichever window it is.
    fn pane_eval(
        &mut self,
        id: i32,
        session: Option<&str>,
        expression: &str,
        callback: impl FnOnce(&mut Shell, Result<serde_json::Value, String>) + 'static,
    ) {
        let doc = world::Doc {
            session: session.map(str::to_string),
            frame: None,
        };
        self.with_browser_window(Some(id), |s| {
            s.world_eval(id, &doc, expression, Eval::VALUE, callback)
        });
    }

    /// The sessions of pane `id`'s documents: its own, then its cross-site frames'.
    fn pane_sessions(&self, id: i32) -> Vec<PwDoc> {
        std::iter::once(None)
            .chain(self.frame_sessions(id).into_iter().map(Some))
            .collect()
    }

    /// The origin of a document of pane `id`, from the browser process: CEF's main frame
    /// URL for the pane's own session, `Target.getTargetInfo` for a frame's.
    fn document_origin(
        &mut self,
        id: i32,
        session: PwDoc,
        then: impl FnOnce(&mut Shell, Option<String>) + 'static,
    ) {
        let Some(session) = session else {
            let url = self
                .with_browser_window(Some(id), |s| {
                    s.pane_by_id(id)
                        .and_then(|p| p.browser.as_ref())
                        .and_then(|b| b.main_frame())
                        .map(|f| CefString::from(&f.url()).to_string())
                })
                .unwrap_or_default();
            return then(self, pw::origin(&url));
        };
        self.pane_call(
            id,
            Some(&session),
            "Target.getTargetInfo",
            serde_json::json!({}),
            move |s, r| {
                let url = r
                    .ok()
                    .and_then(|v| v["targetInfo"]["url"].as_str().map(str::to_string))
                    .unwrap_or_default();
                then(s, pw::origin(&url))
            },
        );
    }

    /// `__ermine:pw:submitted` from pane `browser`: look in each of its documents for the
    /// login that was submitted.
    pub(super) fn password_submitted(&mut self, browser: i32) {
        let sessions = self.with_browser_window(Some(browser), |s| {
            if s.pane_private(browser) {
                return Vec::new();
            }
            s.pane_sessions(browser)
        });
        if sessions.is_empty() {
            return;
        }
        // The form's navigation waits until every document answered and the answering
        // one's origin is known, at most HOLD_MAX (`passwords::hold`).
        tracing::debug!(browser, "passwords: a login was submitted");
        crate::passwords::hold(browser, HOLD_MAX);
        let timer = std::thread::Builder::new()
            .name("ermine-pw-hold".into())
            .spawn(move || {
                std::thread::sleep(HOLD_MAX);
                crate::passwords::release(browser);
            });
        if timer.is_err() {
            crate::passwords::release(browser);
        }
        let left = Rc::new(std::cell::Cell::new(sessions.len()));
        for session in sessions {
            let code = call_js("take()");
            let at = session.clone();
            let left = left.clone();
            let answered = move || {
                left.set(left.get().saturating_sub(1));
                if left.get() == 0 {
                    crate::passwords::release(browser);
                }
            };
            self.pane_eval(browser, session.as_deref(), &code, move |s, r| {
                let Some(c) = r.ok().as_ref().and_then(Captured::from_json) else {
                    return answered();
                };
                s.document_origin(browser, at, move |s, origin| {
                    answered();
                    match origin {
                        Some(o) if o == c.origin => s.offer_save(browser, o, c, false),
                        o => tracing::info!(
                            browser,
                            frame = ?o,
                            page = c.origin,
                            "passwords: a login whose document is not the frame's origin"
                        ),
                    }
                });
            });
        }
    }

    /// Offer to save `c`, submitted (or, `manual`, read for `:password-save`) in a
    /// document of `origin` in pane `browser`.
    fn offer_save(&mut self, browser: i32, origin: String, c: Captured, manual: bool) {
        let (private, page) = self.with_browser_window(Some(browser), |s| {
            (
                s.pane_private(browser),
                s.pane_by_id(browser).map(|p| p.url.clone()),
            )
        });
        let Some(page) = page else { return };
        if private {
            if manual {
                self.error("Passwords are not saved in private tabs".into());
            }
            return;
        }
        let host = pw::host(&origin).to_string();
        match pw::may_save(&origin) {
            Ok(()) => {}
            Err(pw::Refusal::Insecure) => {
                return self.info(format!(
                    "Not saving the password: {host} is not https, the password went unencrypted"
                ));
            }
            Err(pw::Refusal::NoOrigin) => return,
        }
        if !manual {
            let on = self
                .core
                .config
                .get_for("passwords.save", Some(&page))
                .as_bool()
                .unwrap_or(true);
            if !on || self.never().contains(&origin) {
                return;
            }
        }
        if let Some(why) = store().missing() {
            if manual || !std::mem::replace(&mut self.passwords.told_missing, true) {
                self.error(format!("Passwords are not saved: {why}"));
            }
            return;
        }
        let now = Instant::now();
        self.passwords
            .first_steps
            .retain(|(_, _, _, at)| now.duration_since(*at) < FIRST_STEP_FOR);
        if c.pass.is_empty() {
            // A username-only step: its password comes on the next page.
            if manual {
                return self.error("No password in the form".into());
            }
            self.passwords
                .first_steps
                .retain(|(b, o, _, _)| (*b, o) != (browser, &origin));
            self.passwords
                .first_steps
                .push((browser, origin, c.user, now));
            self.passwords.first_steps.truncate(16);
            return;
        }
        let user = if c.user.is_empty() {
            self.passwords
                .first_steps
                .iter()
                .rev()
                .find(|(b, o, _, _)| (*b, o) == (browser, &origin))
                .map(|(_, _, u, _)| u.clone())
                .unwrap_or_default()
        } else {
            c.user
        };
        let login = Login::new(origin, user);
        if self.passwords.asking.contains(&login) {
            return;
        }
        let pass = Secret::new(c.pass);
        self.with_logins(move |s| {
            if !s.passwords.logins.contains(&login) {
                return s.ask_save(login, pass, false);
            }
            let l = login.clone();
            on_store(
                move |st| st.get(&l),
                move |s, r| match r {
                    Ok(Some(old)) if old.expose() == pass.expose() => {
                        if manual {
                            s.info_unlogged(
                                "passwords: saved already",
                                format!("The password for {} is saved already", shown_user(&login)),
                            );
                        }
                    }
                    Ok(_) => s.ask_save(login, pass, true),
                    Err(e) => s.error(format!("Passwords: {e}")),
                },
            );
        });
    }

    fn ask_save(&mut self, login: Login, pass: Secret, update: bool) {
        let host = pw::host(&login.origin).to_string();
        let title = if update {
            format!(
                "Update the saved password for {} on {host}? (y/n, N: never for this site)",
                shown_user(&login)
            )
        } else {
            format!(
                "Save password for {} on {host}? (y/n, N: never for this site)",
                shown_user(&login)
            )
        };
        tracing::info!(
            origin = login.origin,
            update,
            "passwords: asking to save a login"
        );
        self.passwords.asking.push(login.clone());
        self.ask_yesno(
            title,
            true,
            Box::new(move |s, yes| {
                s.passwords.asking.retain(|l| l != &login);
                if !yes {
                    if std::mem::take(&mut s.prompt_save) {
                        s.never().add(&login.origin);
                        s.save_never();
                        s.reload_password_pages();
                        s.info(format!("Never saving passwords on {host}"));
                    }
                    return;
                }
                let l = login.clone();
                on_store(
                    move |st| st.set(&l, &pass),
                    move |s, r| match r {
                        Ok(()) => {
                            tracing::info!(origin = login.origin, "passwords: saved a login");
                            if !s.passwords.logins.contains(&login) {
                                s.passwords.logins.push(login.clone());
                                s.passwords.logins.sort();
                            }
                            s.reload_password_pages();
                            s.info_unlogged(
                                "passwords: saved",
                                format!(
                                    "{} the password for {} on {host}",
                                    if update { "Updated" } else { "Saved" },
                                    shown_user(&login)
                                ),
                            );
                        }
                        Err(e) => s.error(format!("Passwords: saving: {e}")),
                    },
                );
            }),
        );
    }

    /// The document of the current pane a fill or a save is for: the one whose login field
    /// has the focus, else the page if it has a login form, else the first frame that has
    /// one. `then` gets its session and its origin (from the browser), or an error.
    fn login_document(
        &mut self,
        then: impl FnOnce(&mut Shell, Result<(i32, PwDoc, String), String>) + 'static,
    ) {
        let Some(pane) = self.current_id() else {
            return then(self, Err("No page".into()));
        };
        let sessions = self.pane_sessions(pane);
        let n = sessions.len();
        let state: Rc<RefCell<Probes>> = Rc::new(RefCell::new((
            n,
            Vec::new(),
            Some(Box::new(then) as DocThen),
        )));
        for (i, session) in sessions.into_iter().enumerate() {
            let state = state.clone();
            let code = call_js("probe()");
            let at = session.clone();
            self.pane_eval(pane, session.as_deref(), &code, move |s, r| {
                let done = {
                    let mut st = state.borrow_mut();
                    st.0 -= 1;
                    if let Ok(v) = r {
                        st.1.push((i, at, v));
                    }
                    (st.0 == 0).then(|| (st.2.take(), std::mem::take(&mut st.1)))
                };
                let Some((Some(then), mut answers)) = done else {
                    return;
                };
                answers.sort_by_key(|(i, _, _)| *i);
                let flag = |v: &serde_json::Value, k: &str| v[k].as_bool() == Some(true);
                let pick = answers
                    .iter()
                    .find(|(_, _, v)| flag(v, "focus"))
                    .or_else(|| answers.iter().find(|(_, _, v)| flag(v, "form")));
                let Some((_, session, v)) = pick.cloned() else {
                    return then(s, Err("No login form on this page".into()));
                };
                let claimed = v["origin"].as_str().unwrap_or_default().to_string();
                s.document_origin(pane, session.clone(), move |s, origin| match origin {
                    Some(o) if o == claimed => then(s, Ok((pane, session, o))),
                    Some(o) => then(s, Err(format!("The login form's frame is no longer {o}"))),
                    None => then(s, Err("The login form is not on an http(s) page".into())),
                });
            });
        }
    }

    /// `:password-fill [-u]`.
    pub(super) fn cmd_password_fill(&mut self, user_only: bool) {
        self.login_document(move |s, r| {
            let (pane, session, origin) = match r {
                Ok(t) => t,
                Err(e) => return s.error(e),
            };
            s.with_logins(move |s| {
                if let Some(e) = &s.passwords.error {
                    return s.error(format!("Passwords: {e}"));
                }
                let logins: Vec<Login> = pw::for_origin(&s.passwords.logins, &origin)
                    .into_iter()
                    .cloned()
                    .collect();
                match logins.len() {
                    0 => s.error(format!("No saved login for {}", pw::host(&origin))),
                    1 => s.fill_login(pane, session, logins[0].clone(), user_only),
                    _ => {
                        let items = logins.iter().map(shown_user).collect();
                        s.ask(Prompt {
                            title: format!("Fill which login for {}?", pw::host(&origin)),
                            kind: PromptKind::Choice {
                                items,
                                selected: 0,
                                on_answer: Box::new(move |s: &mut Shell, i: Option<usize>| {
                                    if let Some(l) = i.and_then(|i| logins.get(i)) {
                                        s.fill_login(pane, session, l.clone(), user_only);
                                    }
                                }),
                            },
                        });
                    }
                }
            });
        });
    }

    fn fill_login(&mut self, pane: i32, session: PwDoc, login: Login, user_only: bool) {
        if user_only {
            return self.send_fill(pane, session, login, Secret::new(String::new()), true);
        }
        let l = login.clone();
        on_store(
            move |st| st.get(&l),
            move |s, r| match r {
                Ok(Some(pass)) => s.send_fill(pane, session, login, pass, false),
                Ok(None) => {
                    s.error_unlogged(
                        "passwords: no longer saved",
                        format!("The login for {} is no longer saved", shown_user(&login)),
                    );
                    s.passwords.loaded = false;
                }
                Err(e) => s.error(format!("Passwords: {e}")),
            },
        );
    }

    fn send_fill(
        &mut self,
        pane: i32,
        session: PwDoc,
        login: Login,
        pass: Secret,
        user_only: bool,
    ) {
        let q = |t: &str| serde_json::to_string(t).unwrap_or_default();
        let expression = Secret::new(call_js(&format!(
            "fill({}, {}, {}, {user_only})",
            q(&login.origin),
            q(&login.user),
            q(pass.expose())
        )));
        drop(pass);
        self.pane_eval(
            pane,
            session.as_deref(),
            expression.expose(),
            move |s, r| match r.as_ref().map(|v| v.as_str().unwrap_or_default()) {
                Ok("origin") => s.error(format!(
                    "Not filled: the frame left {}",
                    pw::host(&login.origin)
                )),
                Ok("no form") | Ok("nothing") | Ok("") => s.error("No login fields to fill".into()),
                Ok(what) => s.info_unlogged(
                    "passwords: filled",
                    format!("Filled the {what} for {}", shown_user(&login)),
                ),
                Err(e) => s.error(format!("password-fill: {e}")),
            },
        );
    }

    /// `:password-save`: the focused (or first) login form, now.
    pub(super) fn cmd_password_save(&mut self) {
        self.login_document(|s, r| {
            let (pane, session, origin) = match r {
                Ok(t) => t,
                Err(e) => return s.error(e),
            };
            let code = call_js("read()");
            s.pane_eval(pane, session.as_deref(), &code, move |s, r| {
                match r.ok().as_ref().and_then(Captured::from_json) {
                    Some(c) if c.origin == origin => s.offer_save(pane, origin, c, true),
                    Some(_) => s.error("The login form's frame changed".into()),
                    None => s.error("No filled login form on this page".into()),
                }
            });
        });
    }

    /// `:password-delete [ORIGIN] [USERNAME]`.
    pub(super) fn cmd_password_delete(&mut self, origin: Option<&str>, user: Option<&str>) {
        let origin = match origin {
            Some(o) => match pw::origin(o) {
                Some(o) => o,
                None => return self.error(format!("Not an origin: {o}")),
            },
            None => match self.cur_pane().and_then(|p| pw::origin(&p.url)) {
                Some(o) => o,
                None => return self.error("password-delete: this page has no saved logins".into()),
            },
        };
        if let Some(user) = user {
            return self.delete_login(Login::new(origin, user));
        }
        self.with_logins(move |s| {
            let logins: Vec<Login> = pw::for_origin(&s.passwords.logins, &origin)
                .into_iter()
                .cloned()
                .collect();
            if logins.is_empty() {
                return s.error(format!("No saved login for {}", pw::host(&origin)));
            }
            let items = logins.iter().map(shown_user).collect();
            s.ask(Prompt {
                title: format!("Delete which saved login for {}?", pw::host(&origin)),
                kind: PromptKind::Choice {
                    items,
                    selected: 0,
                    on_answer: Box::new(move |s: &mut Shell, i: Option<usize>| {
                        if let Some(l) = i.and_then(|i| logins.get(i)) {
                            s.delete_login(l.clone());
                        }
                    }),
                },
            });
        });
    }

    fn delete_login(&mut self, login: Login) {
        let l = login.clone();
        on_store(
            move |st| st.delete(&l),
            move |s, r| {
                s.passwords.logins.retain(|x| x != &login);
                s.reload_password_pages();
                match r {
                    Ok(true) => s.info_unlogged(
                        "passwords: deleted",
                        format!(
                            "Deleted the saved login {} on {}",
                            shown_user(&login),
                            pw::host(&login.origin)
                        ),
                    ),
                    Ok(false) => s.error_unlogged(
                        "passwords: nothing to delete",
                        format!(
                            "No saved login {} on {}",
                            shown_user(&login),
                            pw::host(&login.origin)
                        ),
                    ),
                    Err(e) => s.error(format!("Passwords: deleting: {e}")),
                }
            },
        );
    }

    /// `:password-never [ORIGIN] [--remove]`.
    pub(super) fn cmd_password_never(&mut self, origin: Option<&str>, remove: bool) {
        let origin = match origin
            .map(pw::origin)
            .unwrap_or_else(|| self.cur_pane().and_then(|p| pw::origin(&p.url)))
        {
            Some(o) => o,
            None => return self.error("password-never: not an http(s) site".into()),
        };
        let host = pw::host(&origin).to_string();
        let changed = if remove {
            self.never().remove(&origin)
        } else {
            self.never().add(&origin)
        };
        if changed {
            self.save_never();
            self.reload_password_pages();
        }
        self.info(match (remove, changed) {
            (false, _) => format!("Never saving passwords on {host}"),
            (true, true) => format!("Offering to save passwords on {host} again"),
            (true, false) => format!("{host} is not on the never list"),
        });
    }

    /// `ermine://passwords`: the saved logins (origin and username, no passwords) with
    /// delete links, and the never list.
    pub(super) fn page_passwords(&mut self) -> crate::scheme::Page {
        use super::pages::{esc, page};
        let token = self.urlmarks.token.clone();
        let act = |id: String, cmd: &str, text: &str| {
            format!(
                "<a class=\"act\" id=\"{id}\" href=\"ermine://passwords/do?token={token}&amp;cmd={}\">{text}</a>",
                super::urlmarks::percent_encode(cmd)
            )
        };
        let st = store();
        let mut body = format!(
            "<h1>Passwords</h1><p class=\"desc\">Logins Ermine saved, kept in {} (the \
             passwords never appear here). A login is filled only when you press \
             <code>{}</code> (<code>:password-fill</code>) in its exact origin. \
             <a href=\"ermine://help/guide#passwords\">How it works</a>.</p>",
            esc(&st.name()),
            esc(&self
                .first_key("insert", "password-fill")
                .unwrap_or_else(|| "<Ctrl-Shift-L>".into())),
        );
        if let Some(why) = st.missing() {
            body.push_str(&format!(
                "<p class=\"empty\">Saving passwords is off: {}</p>",
                esc(why)
            ));
        } else if !self.passwords.loaded {
            body.push_str("<p class=\"empty\">Reading the saved logins…</p>");
            self.load_logins();
        } else if let Some(e) = &self.passwords.error {
            body.push_str(&format!(
                "<p class=\"empty\">The saved logins could not be read: {}</p>",
                esc(e)
            ));
        } else if self.passwords.logins.is_empty() {
            body.push_str(
                "<p class=\"empty\">None yet: sign in somewhere and answer <code>y</code>.</p>",
            );
        } else {
            body.push_str(
                "<table class=\"logins\"><tr><th>Site</th><th>Username</th><th></th></tr>",
            );
            for (i, l) in self.passwords.logins.iter().enumerate() {
                body.push_str(&format!(
                    "<tr><td class=\"u\">{}</td><td>{}</td><td>{}</td></tr>",
                    esc(&l.origin),
                    esc(&shown_user(l)),
                    act(
                        format!("delete-{}", i + 1),
                        &pw::delete_command(l),
                        "delete"
                    ),
                ));
            }
            body.push_str("</table>");
        }
        let never: Vec<String> = self.never().origins().to_vec();
        if !never.is_empty() {
            body.push_str("<h2>Never saved</h2><table class=\"never\">");
            for (i, o) in never.iter().enumerate() {
                body.push_str(&format!(
                    "<tr><td class=\"u\">{}</td><td>{}</td></tr>",
                    esc(o),
                    act(
                        format!("never-{}", i + 1),
                        &format!("password-never --remove {}", pw::quote_arg(o)),
                        "offer again"
                    ),
                ));
            }
            body.push_str("</table>");
        }
        page("Passwords", &body)
    }
}

/// A login's username as messages show it.
fn shown_user(l: &Login) -> String {
    if l.user.is_empty() {
        "(no username)".into()
    } else {
        l.user.clone()
    }
}
