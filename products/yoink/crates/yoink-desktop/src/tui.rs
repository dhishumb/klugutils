#[cfg(not(test))]
use crate::clipboard;
use crate::{
    clock::{Clock, Since},
    keys::{self, Scope},
    ops,
    session::{self, NoKey, Session, Via},
    storage::{Layout, State},
    ui::{
        detail::{DetailState, EditMode as DetailEditMode},
        first_run::{
            AdoptState, CreateState, CreateStep, FirstRunState, FirstRunStep,
            MENU_ITEMS as FIRST_RUN_MENU_ITEMS,
        },
        generator::GeneratorState,
        help::HelpView,
        list::{ListMode, ListOverlay, ListScreenState},
        settings::{
            CategoryOverlay, MENU_ITEMS, ManageCategoriesState, PasswordChangeState, PasswordStep,
            SettingsState, SettingsView, TimeoutEditState, WhichTimeout,
        },
        unlock::{UnlockMode, UnlockState},
    },
};
use crossterm::{
    event::{
        self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, backend::CrosstermBackend};
use std::io::{self, Stdout};
use std::time::Duration;
use yoink_core::{
    Error, Result,
    generator::{self as gen_lib, Spec},
    model::{Category, Entry, Vault},
    store::Store,
};

enum Screen {
    FirstRun(FirstRunState),
    Unlock(UnlockState),
    List(ListScreenState),
    Detail(DetailState),
    Generator(GeneratorState),
    Settings(SettingsState),
}

struct App {
    layout: Layout,
    /// The open vault, and how its key was had.
    session: Option<Session>,
    /// The open vault's entries and settings, as shown.
    vault: Vault,
    screen: Screen,
    /// The `?` help, open over `screen`.
    help: Option<HelpView>,
    /// The footer's page ([`keys::PAGE_KEY`] turns it); back to the first
    /// whenever the scope changes.
    foot_page: usize,
    /// The last key, on the monotonic and the wall clock (a machine asleep
    /// counts as idle).
    last_activity: Since,
    /// A replica's background pull (idle on a vault of its own).
    puller: crate::replica::Puller,
}

/// What a key did: no arm took it, an arm took it, or it quits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Did {
    Ignored,
    Used,
    Quit,
}

/// A secret to the clipboard, cleared after `clear_after`.
#[cfg(not(test))]
fn copy_secret(text: &str, clear_after: Duration) -> Result<()> {
    clipboard::copy_with_autoclear(text, clear_after)
}

/// Under test the TUI never reaches the system clipboard: a copy is
/// counted, nothing else.
#[cfg(test)]
fn copy_secret(_text: &str, _clear_after: Duration) -> Result<()> {
    tests::COPIES.with(|c| c.set(c.get() + 1));
    Ok(())
}

impl App {
    fn new(layout: Layout) -> Self {
        let mut app = Self {
            layout,
            session: None,
            vault: Vault::new(),
            screen: Screen::Unlock(UnlockState::new(UnlockMode::Keystore)),
            help: None,
            foot_page: 0,
            last_activity: Since::now(),
            puller: Default::default(),
        };
        app.start();
        app
    }

    /// On a replica: the one line an edit gets (`None` on a vault of its
    /// own).
    fn replica_refusal(&self) -> Option<String> {
        self.layout
            .replica_of()
            .map(|h| crate::storage::replica_refusal(h, "this edit"))
    }

    /// The list's "replica of … · as of …" line, with the last pull's
    /// failure in short.
    fn replica_banner(&self) -> Option<String> {
        let line = crate::replica::as_of_line(&self.layout)?;
        Some(match &self.puller.failed {
            Some(_) => format!("{line} · last pull failed (yoink replica pull says why)"),
            None => line,
        })
    }

    /// On a replica, while unlocked: take in a finished pull (the new copy
    /// reopened and shown), and start the next when due. Never waits.
    fn tick_replica(&mut self) {
        if self.layout.replica_of().is_none() {
            return;
        }
        if let Some(Ok(crate::replica::Pulled::Updated { .. })) = self.puller.poll()
            && let Some(s) = &self.session
        {
            let (key, via) = (s.key.clone(), s.via);
            if let Ok(fresh) = session::open_with(&self.layout, key, via)
                && let Ok(v) = fresh.store.load_vault()
            {
                self.vault = v;
                self.session = Some(fresh);
            }
        }
        if let Some(s) = &self.session
            && self.puller.due(std::time::Instant::now())
        {
            let key = s.key.clone();
            self.puller.start(&self.layout, &key);
        }
    }

    /// What the vault's state calls for: a first run, a migration, or the
    /// key from the keystore (the transfer password when it is not there).
    fn start(&mut self) {
        self.screen = match self.layout.state() {
            State::Empty => {
                Screen::FirstRun(FirstRunState::new(self.layout.db.display().to_string()))
            }
            State::Legacy(p) => Screen::Unlock(UnlockState::new(UnlockMode::Migrate {
                from: p.display().to_string(),
            })),
            State::Ready => match session::from_keystore(&self.layout, true) {
                Ok(s) => match self.enter(s) {
                    Ok(()) => return,
                    Err(e) => {
                        let mut st = UnlockState::new(UnlockMode::Keystore);
                        st.error = Some(e.to_string());
                        Screen::Unlock(st)
                    }
                },
                Err(why) => Screen::Unlock(self.password_screen(&why)),
            },
        };
    }

    /// The unlock screen for a keystore that did not give the key.
    fn password_screen(&self, why: &NoKey) -> UnlockState {
        let store = matches!(why, NoKey::Missing | NoKey::WrongKey);
        let why = match why {
            NoKey::Missing | NoKey::WrongKey => format!(
                "no key for this vault in this machine's {}: the transfer password puts it there",
                self.layout.keyring.store.noun()
            ),
            NoKey::Unavailable(w) => {
                format!("no keystore here ({w}): the key stays in memory until yoink quits")
            }
            other => other.line(&self.layout),
        };
        UnlockState::new(UnlockMode::Password { why, store })
    }

    /// Show the vault `s` opened.
    fn enter(&mut self, s: Session) -> Result<()> {
        self.vault = s.store.load_vault()?;
        self.session = Some(s);
        self.screen = Screen::List(ListScreenState::new());
        Ok(())
    }

    fn lock(&mut self) {
        let via = self.session.as_ref().map(|s| s.via);
        self.puller.forget();
        self.session = None;
        self.vault = Vault::new();
        self.help = None;
        self.screen = Screen::Unlock(UnlockState::new(match via {
            Some(Via::Keystore) => UnlockMode::Keystore,
            _ => UnlockMode::Password {
                why: "locked: the key was in memory only".into(),
                store: false,
            },
        }));
    }

    fn touch(&mut self) {
        self.last_activity = Since::now();
    }

    fn idle_too_long(&self) -> bool {
        self.idle_too_long_after(self.last_activity.elapsed())
    }

    /// Whether an open vault idle for `idle` locks now.
    fn idle_too_long_after(&self, idle: Duration) -> bool {
        !matches!(self.screen, Screen::Unlock(_)) && idle >= self.idle_lock_duration()
    }

    /// On the unlock screen, which the idle lock leaves alone: a password
    /// typed and left there for the idle time is forgotten (zeroed).
    /// Whether there was one.
    fn forget_idle_typing(&mut self, idle: Duration) -> bool {
        if idle < self.idle_lock_duration() {
            return false;
        }
        let Screen::Unlock(s) = &mut self.screen else {
            return false;
        };
        if s.password.is_empty() && s.first.is_none() {
            return false;
        }
        zeroize::Zeroize::zeroize(&mut s.password);
        s.first = None;
        true
    }

    /// The idle lock in effect: at most 24 h, whatever the setting says.
    fn idle_lock_duration(&self) -> Duration {
        Duration::from_secs(self.vault.settings.idle_lock_effective_secs())
    }

    /// The clipboard clear in effect: at most 24 h.
    fn clipboard_clear_duration(&self) -> Duration {
        Duration::from_secs(self.vault.settings.clipboard_clear_effective_secs())
    }

    fn store(&self) -> Result<&Store> {
        self.session
            .as_ref()
            .map(|s| &s.store)
            .ok_or_else(|| Error::Locked("the vault is locked".into()))
    }

    /// One entry written to the vault, in place.
    fn save_entry(&self, e: &Entry) -> Result<()> {
        self.store()?.put(e)
    }

    fn save_settings(&self) -> Result<()> {
        self.store()?.save_settings(&self.vault.settings)
    }
}

pub fn run(layout: Layout) -> Result<()> {
    // No vault? Don't error — drop into the first-run screen instead.
    session::set_quiet();
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let result = run_loop(&mut terminal, layout);

    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    )?;
    terminal.show_cursor()?;

    result
}

fn run_loop(terminal: &mut Terminal<CrosstermBackend<Stdout>>, layout: Layout) -> Result<()> {
    let mut app = App::new(layout);

    loop {
        app.tick_replica();
        terminal.draw(|f| draw(f, &mut app))?;

        if app.idle_too_long() {
            app.lock();
            continue;
        }
        app.forget_idle_typing(app.last_activity.elapsed());

        if !event::poll(Duration::from_millis(250))? {
            continue;
        }
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        app.touch();

        if handle_key(&mut app, key.code, key.modifiers)? == Did::Quit {
            return Ok(());
        }
    }
}

/// The screen, and the help over it when open. The footer of the scope
/// the keys go to gets the page [`keys::PAGE_KEY`] turned to.
fn draw(f: &mut ratatui::Frame, app: &mut App) {
    let area = f.area();
    let page = if app.help.is_some() { 0 } else { app.foot_page };
    let banner = app.replica_banner();
    if let Screen::List(s) = &mut app.screen {
        s.banner = banner;
    }
    match &mut app.screen {
        Screen::FirstRun(s) => crate::ui::first_run::render(f, area, s, page),
        Screen::Unlock(s) => crate::ui::unlock::render(f, area, s, page),
        Screen::List(s) => crate::ui::list::render(f, area, &app.vault, s, page),
        Screen::Detail(s) => crate::ui::detail::render(f, area, s, page),
        Screen::Generator(s) => crate::ui::generator::render(f, area, s, page),
        Screen::Settings(s) => {
            let vault_path = app.layout.db.display().to_string();
            let ctx = crate::ui::settings::MenuContext {
                idle_secs: app.vault.settings.idle_lock_secs,
                clip_secs: app.vault.settings.clipboard_clear_secs,
                vault_path: &vault_path,
                custom_category_count: app.vault.settings.custom_categories.len(),
                custom_categories: &app.vault.settings.custom_categories,
            };
            crate::ui::settings::render(f, area, s, ctx, page);
        }
    }
    if let Some(view) = &mut app.help {
        crate::ui::help::render(f, area, view, app.foot_page);
    }
}

/// Which rows of the key table apply on `screen`.
fn key_scope(screen: &Screen) -> Scope {
    match screen {
        Screen::FirstRun(s) => match s.step {
            FirstRunStep::Menu { .. } => Scope::FirstRun,
            FirstRunStep::CreateNew(_) => Scope::FirstRunNew,
            FirstRunStep::AdoptExisting(_) => Scope::FirstRunAdopt,
        },
        Screen::Unlock(_) => Scope::Unlock,
        Screen::List(s) => s.scope(),
        Screen::Detail(s) => s.scope(),
        Screen::Generator(_) => Scope::Generator,
        Screen::Settings(s) => s.scope(),
    }
}

/// The scope the next key goes to: the help when it is open.
fn current_scope(app: &App) -> Scope {
    if app.help.is_some() {
        Scope::Help
    } else {
        key_scope(&app.screen)
    }
}

/// A key as the table writes it (`j`, `Space`, `Shift+Tab`, `ctrl+u`,
/// `F1`); `None` for keys the table has no name for.
fn key_name(code: KeyCode, mods: KeyModifiers) -> Option<String> {
    let base = match code {
        KeyCode::Char(' ') => "Space".to_string(),
        KeyCode::Char(c) => c.to_string(),
        KeyCode::Enter => "Enter".into(),
        KeyCode::Esc => "Esc".into(),
        KeyCode::Tab => "Tab".into(),
        KeyCode::BackTab => "Shift+Tab".into(),
        KeyCode::Backspace => "Backspace".into(),
        KeyCode::Up => "Up".into(),
        KeyCode::Down => "Down".into(),
        KeyCode::Left => "Left".into(),
        KeyCode::Right => "Right".into(),
        KeyCode::PageUp => "PageUp".into(),
        KeyCode::PageDown => "PageDown".into(),
        KeyCode::Home => "Home".into(),
        KeyCode::End => "End".into(),
        KeyCode::Delete => "Delete".into(),
        KeyCode::Insert => "Insert".into(),
        KeyCode::F(n) => format!("F{n}"),
        _ => return None,
    };
    Some(if mods.contains(KeyModifiers::CONTROL) {
        format!("ctrl+{base}")
    } else if mods.contains(KeyModifiers::ALT) {
        format!("alt+{base}")
    } else {
        base
    })
}

fn handle_key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> Result<Did> {
    let before = current_scope(app);
    let did = dispatch_key(app, code, mods);
    if current_scope(app) != before {
        app.foot_page = 0;
    }
    did
}

/// The global keys first (`F2` the footer's page, `F1` the help), then the
/// help when it is open, `?` where the table binds it, and the screen.
/// A key with Ctrl or Alt reaches a screen only where the table binds it
/// (`ctrl+u` in the search), so a held modifier never types or acts.
fn dispatch_key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> Result<Did> {
    let plain = !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
    if code == KeyCode::F(2) && plain {
        app.foot_page = app.foot_page.wrapping_add(1);
        return Ok(Did::Used);
    }
    if let Some(view) = &mut app.help {
        if !plain {
            return Ok(Did::Ignored);
        }
        if code == KeyCode::F(1) {
            app.help = None;
            return Ok(Did::Used);
        }
        let (did, close) = handle_help(view, code);
        if close {
            app.help = None;
        }
        return Ok(did);
    }
    let scope = key_scope(&app.screen);
    if plain && (code == KeyCode::F(1) || (code == KeyCode::Char('?') && keys::binds(scope, "?"))) {
        app.help = Some(HelpView::open(scope));
        return Ok(Did::Used);
    }
    if !plain && !key_name(code, mods).is_some_and(|k| keys::binds(scope, &k)) {
        return Ok(Did::Ignored);
    }
    match &mut app.screen {
        Screen::FirstRun(_) => handle_first_run(app, code, mods),
        Screen::Unlock(_) => handle_unlock(app, code),
        Screen::List(_) => handle_list(app, code, mods),
        Screen::Detail(_) => handle_detail(app, code),
        Screen::Generator(_) => handle_generator(app, code),
        Screen::Settings(_) => handle_settings(app, code, mods),
    }
}

/// A key while the help is open ([`HelpNav`](klug_help::HelpNav)'s
/// drill-down): printable keys filter across every topic, Backspace takes
/// one back, Right / Left / Tab / Shift+Tab switch topic (wrapping), the
/// arrows and PgUp / PgDn move, Esc clears the filter and then closes.
/// The second value is true to close.
fn handle_help(view: &mut HelpView, code: KeyCode) -> (Did, bool) {
    let help = &view.help;
    let nav = &mut view.nav;
    match code {
        KeyCode::Esc => {
            let closed = nav.clear_or_close() == klug_help::Escape::Closed;
            return (Did::Used, closed);
        }
        KeyCode::Backspace => nav.backspace(),
        KeyCode::Right | KeyCode::Tab => nav.next_topic(help),
        KeyCode::Left | KeyCode::BackTab => nav.prev_topic(help),
        KeyCode::Down => nav.down(help, 1),
        KeyCode::Up => nav.up(1),
        KeyCode::PageDown => nav.page_down(help, 10),
        KeyCode::PageUp => nav.page_up(10),
        KeyCode::Char(c) => nav.type_char(c),
        _ => return (Did::Ignored, false),
    }
    (Did::Used, false)
}

fn handle_first_run(app: &mut App, code: KeyCode, mods: KeyModifiers) -> Result<Did> {
    enum Effect {
        Ignored,
        None,
        Quit,
        CreateVault(String),
        AdoptVault(std::path::PathBuf),
    }

    let effect = {
        let Screen::FirstRun(state) = &mut app.screen else {
            return Ok(Did::Ignored);
        };
        let step = state.step.clone();
        match step {
            FirstRunStep::Menu { mut cursor } => match code {
                KeyCode::Esc | KeyCode::Char('q') => Effect::Quit,
                KeyCode::Up | KeyCode::Char('k') => {
                    cursor = cursor.saturating_sub(1);
                    state.step = FirstRunStep::Menu { cursor };
                    Effect::None
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if cursor + 1 < FIRST_RUN_MENU_ITEMS.len() {
                        cursor += 1;
                    }
                    state.step = FirstRunStep::Menu { cursor };
                    Effect::None
                }
                KeyCode::Enter => {
                    state.step = match cursor {
                        0 => FirstRunStep::CreateNew(CreateState::new()),
                        _ => FirstRunStep::AdoptExisting(AdoptState::default()),
                    };
                    Effect::None
                }
                _ => Effect::Ignored,
            },
            FirstRunStep::CreateNew(mut cs) => match code {
                KeyCode::Esc => {
                    state.step = FirstRunStep::Menu { cursor: 0 };
                    Effect::None
                }
                KeyCode::Enter => match cs.step {
                    CreateStep::Password => {
                        if cs.password.len() < 8 {
                            cs.error =
                                Some("the transfer password must be at least 8 characters".into());
                            state.step = FirstRunStep::CreateNew(cs);
                        } else {
                            cs.step = CreateStep::Confirm;
                            cs.error = None;
                            state.step = FirstRunStep::CreateNew(cs);
                        }
                        Effect::None
                    }
                    CreateStep::Confirm => {
                        if cs.password != cs.confirm {
                            cs.error = Some("passwords did not match".into());
                            cs.confirm.clear();
                            cs.step = CreateStep::Confirm;
                            state.step = FirstRunStep::CreateNew(cs);
                            Effect::None
                        } else {
                            Effect::CreateVault(cs.password.clone())
                        }
                    }
                },
                KeyCode::Backspace => {
                    cs.field_mut().pop();
                    state.step = FirstRunStep::CreateNew(cs);
                    Effect::None
                }
                KeyCode::Char(c) if !mods.contains(KeyModifiers::CONTROL) => {
                    cs.field_mut().push(c);
                    state.step = FirstRunStep::CreateNew(cs);
                    Effect::None
                }
                _ => Effect::Ignored,
            },
            FirstRunStep::AdoptExisting(mut a) => match code {
                KeyCode::Esc => {
                    state.step = FirstRunStep::Menu { cursor: 0 };
                    Effect::None
                }
                KeyCode::Enter => {
                    let trimmed = a.path.trim();
                    if trimmed.is_empty() {
                        a.error = Some("path cannot be empty".into());
                        state.step = FirstRunStep::AdoptExisting(a);
                        Effect::None
                    } else {
                        Effect::AdoptVault(expand_tilde(trimmed))
                    }
                }
                KeyCode::Backspace => {
                    a.path.pop();
                    state.step = FirstRunStep::AdoptExisting(a);
                    Effect::None
                }
                KeyCode::Char(c) if !mods.contains(KeyModifiers::CONTROL) => {
                    a.path.push(c);
                    state.step = FirstRunStep::AdoptExisting(a);
                    Effect::None
                }
                _ => Effect::Ignored,
            },
        }
    };

    match effect {
        Effect::Ignored => Ok(Did::Ignored),
        Effect::None => Ok(Did::Used),
        Effect::Quit => Ok(Did::Quit),
        Effect::CreateVault(password) => {
            match ops::init(&app.layout, &password).and_then(|s| app.enter(s)) {
                Ok(()) => {}
                Err(e) => {
                    if let Screen::FirstRun(state) = &mut app.screen
                        && let FirstRunStep::CreateNew(cs) = &mut state.step
                    {
                        cs.error = Some(e.to_string());
                    }
                }
            }
            Ok(Did::Used)
        }
        Effect::AdoptVault(path) => {
            match crate::storage::check_vault_file(&path) {
                Ok(()) => {
                    app.screen = Screen::Unlock(UnlockState::new(UnlockMode::Adopt { path }));
                }
                Err(e) => {
                    if let Screen::FirstRun(state) = &mut app.screen
                        && let FirstRunStep::AdoptExisting(a) = &mut state.step
                    {
                        a.error = Some(e.to_string());
                    }
                }
            }
            Ok(Did::Used)
        }
    }
}

fn handle_unlock(app: &mut App, code: KeyCode) -> Result<Did> {
    let Screen::Unlock(state) = &mut app.screen else {
        return Ok(Did::Ignored);
    };
    match code {
        KeyCode::Esc => return Ok(Did::Quit),
        KeyCode::Enter => {
            let mode = state.mode.clone();
            let password = std::mem::take(&mut state.password);
            // A 1.x master password is typed twice: the first Enter keeps
            // it and asks again; two different answers start over, with
            // nothing decrypted or written.
            if matches!(mode, UnlockMode::Migrate { .. }) {
                match state.first.take() {
                    None => {
                        state.first = Some(zeroize::Zeroizing::new(password));
                        state.error = None;
                        return Ok(Did::Used);
                    }
                    Some(first) if *first != password => {
                        state.error = Some(ops::DIFFER.to_string());
                        return Ok(Did::Used);
                    }
                    Some(_) => {}
                }
            }
            let opened = unlock_with(&app.layout, &mode, &password);
            match opened {
                Ok(s) => {
                    if let Err(e) = app.enter(s)
                        && let Screen::Unlock(state) = &mut app.screen
                    {
                        state.error = Some(e.to_string());
                    }
                }
                Err(e) => {
                    let wrong = matches!(&e, Error::BadPassword)
                        || e.to_string().contains("wrong transfer password");
                    if let Screen::Unlock(state) = &mut app.screen {
                        if wrong {
                            state.attempts += 1;
                            state.error = Some(format!("wrong password (try #{})", state.attempts));
                        } else if matches!(mode, UnlockMode::Keystore) {
                            // The keystore no longer gives it: the password.
                            let why = match session::from_keystore(&app.layout, true) {
                                Err(why) => why,
                                Ok(_) => NoKey::Failed(e),
                            };
                            *state = app_password_screen(&app.layout, &why);
                        } else {
                            state.error = Some(e.to_string());
                        }
                    }
                }
            }
        }
        KeyCode::Backspace => {
            state.password.pop();
        }
        KeyCode::Char(c) if state.wants_password() => state.password.push(c),
        _ => return Ok(Did::Ignored),
    }
    Ok(Did::Used)
}

/// [`App::password_screen`] without the app.
fn app_password_screen(layout: &Layout, why: &NoKey) -> UnlockState {
    let store = matches!(why, NoKey::Missing | NoKey::WrongKey);
    UnlockState::new(UnlockMode::Password {
        why: why.line(layout),
        store,
    })
}

/// Open the vault the way the unlock screen's mode says.
fn unlock_with(layout: &Layout, mode: &UnlockMode, password: &str) -> Result<Session> {
    match mode {
        UnlockMode::Keystore => {
            session::from_keystore(layout, true).map_err(|why| Error::Locked(why.line(layout)))
        }
        UnlockMode::Password { store, .. } => {
            let k = session::key_from_password(layout, password)?;
            let s = session::open_with(layout, k.clone(), Via::Password)?;
            if *store && layout.keyring.write(&k).is_ok() {
                return Ok(Session {
                    via: Via::Keystore,
                    ..s
                });
            }
            Ok(s)
        }
        UnlockMode::Migrate { .. } => {
            ops::migrate(layout, password, None)?;
            let fresh = Layout::at_in(&klug_paths::System, layout.dir.clone())?;
            match session::from_keystore(&fresh, true) {
                Ok(s) => Ok(s),
                Err(_) => {
                    let k = session::key_from_password(&fresh, password)?;
                    session::open_with(&fresh, k, Via::Password)
                }
            }
        }
        UnlockMode::Adopt { path } => ops::adopt(layout, path, false, password),
    }
}

fn handle_list(app: &mut App, code: KeyCode, mods: KeyModifiers) -> Result<Did> {
    // Handle overlays first.
    if let Screen::List(state) = &mut app.screen
        && let Some(overlay) = state.overlay.clone()
    {
        return handle_list_overlay(app, code, overlay);
    }

    let clip_dur = app.clipboard_clear_duration();
    let available_categories = app.vault.settings.available_categories();
    let refusal = app.replica_refusal();

    let Screen::List(state) = &mut app.screen else {
        return Ok(Did::Ignored);
    };
    let mode = state.mode;
    // A replica: add, delete and edit say where edits happen instead.
    if mode == ListMode::Normal
        && matches!(code, KeyCode::Char('a' | 'd' | 'e'))
        && let Some(line) = refusal
    {
        state.status = Some(line);
        return Ok(Did::Used);
    }
    let visible = state.visible(&app.vault);
    let visible_len = visible.len();
    let selected_id = visible.get(state.selected_entry).map(|e| e.id);
    let selected_title = visible.get(state.selected_entry).map(|e| e.title.clone());

    match mode {
        ListMode::Normal => match code {
            KeyCode::Esc | KeyCode::Char('q') => return Ok(Did::Quit),
            KeyCode::Char('/') => {
                state.mode = ListMode::Search;
                state.status = None;
            }
            KeyCode::Char('l') => app.lock(),
            KeyCode::Char('g') => app.screen = Screen::Generator(GeneratorState::new()),
            KeyCode::Char('a') => state.open_picker(available_categories),
            KeyCode::Char('d') => {
                if let (Some(id), Some(title)) = (selected_id, selected_title) {
                    state.open_delete(id, title);
                }
            }
            KeyCode::Char('e') => {
                if let Some(id) = selected_id
                    && let Some(entry) = app.vault.get(id)
                {
                    app.screen = Screen::Detail(DetailState::for_edit(entry));
                }
            }
            KeyCode::Enter => {
                if let Some(id) = selected_id {
                    state.open_detail(id);
                }
            }
            KeyCode::Char('y') => {
                if let Some(id) = selected_id
                    && let Some(entry) = app.vault.get(id)
                {
                    copy_secret(&entry.password, clip_dur)?;
                    state.status = Some(format!(
                        "copied {} (clears in {}s)",
                        entry.title,
                        clip_dur.as_secs()
                    ));
                }
            }
            KeyCode::Char('S') | KeyCode::Char('s') => {
                app.screen = Screen::Settings(SettingsState::new());
            }
            // Tab was matched as Char('\t'), which crossterm never sends:
            // it did nothing until 2.4.0.
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => state.move_down(visible_len),
            KeyCode::Up | KeyCode::Char('k') => state.move_up(),
            _ => return Ok(Did::Ignored),
        },
        ListMode::Search => match code {
            KeyCode::Esc | KeyCode::Enter => {
                state.mode = ListMode::Normal;
            }
            KeyCode::Down => state.move_down(visible_len),
            KeyCode::Up => state.move_up(),
            KeyCode::Backspace => {
                state.query.pop();
                state.selected_entry = 0;
            }
            KeyCode::Char('u') if mods.contains(KeyModifiers::CONTROL) => {
                state.query.clear();
                state.selected_entry = 0;
            }
            KeyCode::Char(c) if !mods.contains(KeyModifiers::CONTROL) => {
                state.query.push(c);
                state.status = None;
                state.selected_entry = 0;
            }
            _ => return Ok(Did::Ignored),
        },
    }
    Ok(Did::Used)
}

fn handle_list_overlay(app: &mut App, code: KeyCode, overlay: ListOverlay) -> Result<Did> {
    match overlay {
        ListOverlay::Picker {
            mut selected,
            options,
        } => match code {
            KeyCode::Esc => {
                if let Screen::List(s) = &mut app.screen {
                    s.close_overlay();
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                selected = selected.saturating_sub(1);
                if let Screen::List(s) = &mut app.screen {
                    s.overlay = Some(ListOverlay::Picker { selected, options });
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if selected + 1 < options.len() {
                    selected += 1;
                }
                if let Screen::List(s) = &mut app.screen {
                    s.overlay = Some(ListOverlay::Picker { selected, options });
                }
            }
            KeyCode::Enter => {
                let category: Category = options[selected].clone();
                if let Screen::List(s) = &mut app.screen {
                    s.close_overlay();
                }
                app.screen = Screen::Detail(DetailState::for_new(category));
            }
            _ => return Ok(Did::Ignored),
        },
        ListOverlay::Delete { id, .. } => match code {
            KeyCode::Char('y') => {
                app.vault.remove(id);
                app.store()?.delete(id)?;
                if let Screen::List(s) = &mut app.screen {
                    s.close_overlay();
                    s.status = Some("deleted".into());
                    let new_len = app.vault.entries.len();
                    s.clamp_selection(new_len);
                }
            }
            KeyCode::Char('n') | KeyCode::Esc => {
                if let Screen::List(s) = &mut app.screen {
                    s.close_overlay();
                }
            }
            _ => return Ok(Did::Ignored),
        },
        ListOverlay::Detail { id } => match code {
            KeyCode::Esc | KeyCode::Char('q') => {
                if let Screen::List(s) = &mut app.screen {
                    s.close_overlay();
                }
            }
            KeyCode::Char('y') => {
                let clip_dur = app.clipboard_clear_duration();
                if let Some(entry) = app.vault.get(id) {
                    let pw = zeroize::Zeroizing::new(entry.password.clone());
                    let title = entry.title.clone();
                    copy_secret(&pw, clip_dur)?;
                    if let Screen::List(s) = &mut app.screen {
                        s.close_overlay();
                        s.status = Some(format!(
                            "copied {title} (clears in {}s)",
                            clip_dur.as_secs()
                        ));
                    }
                }
            }
            KeyCode::Char('e') => {
                if let Some(line) = app.replica_refusal() {
                    if let Screen::List(s) = &mut app.screen {
                        s.close_overlay();
                        s.status = Some(line);
                    }
                } else if let Some(entry) = app.vault.get(id) {
                    let next = Screen::Detail(DetailState::for_edit(entry));
                    app.screen = next;
                }
            }
            _ => return Ok(Did::Ignored),
        },
    }
    Ok(Did::Used)
}

fn handle_detail(app: &mut App, code: KeyCode) -> Result<Did> {
    let Screen::Detail(state) = &mut app.screen else {
        return Ok(Did::Ignored);
    };
    match state.edit_mode {
        DetailEditMode::Insert => match code {
            KeyCode::Esc => state.edit_mode = DetailEditMode::Normal,
            KeyCode::Tab | KeyCode::Down => state.move_down(),
            KeyCode::Up | KeyCode::BackTab => state.move_up(),
            KeyCode::Backspace => state.pop_char(),
            KeyCode::Char(c) => state.push_char(c),
            _ => return Ok(Did::Ignored),
        },
        DetailEditMode::Normal => match code {
            // Esc is a no-op here (vim convention) — single Esc from
            // INSERT lands you in NORMAL; a second Esc shouldn't suddenly
            // exit. Use `q` to discard or `s` to save.
            KeyCode::Char('q') => {
                app.screen = Screen::List(ListScreenState::new());
            }
            KeyCode::Char('i') | KeyCode::Char('a') => {
                state.edit_mode = DetailEditMode::Insert;
            }
            KeyCode::Char('j') | KeyCode::Down | KeyCode::Tab => state.move_down(),
            KeyCode::Char('k') | KeyCode::Up | KeyCode::BackTab => state.move_up(),
            // On a field that is not secret, r and g do nothing.
            KeyCode::Char('r') => state.toggle_reveal(),
            KeyCode::Char('g') => {
                if state.current_is_secret() {
                    state.set_current(gen_lib::generate(Spec::default()));
                }
            }
            KeyCode::Char('s') if app.layout.replica_of().is_some() => {
                let mut list = ListScreenState::new();
                list.status = app.replica_refusal();
                app.screen = Screen::List(list);
            }
            KeyCode::Char('s') => {
                let entry = state.to_entry();
                let id = entry.id;
                let new = state.original_id.is_none();
                app.save_entry(&entry)?;
                if new {
                    app.vault.add(entry);
                } else if let Some(existing) = app.vault.get_mut(id) {
                    *existing = entry;
                }
                app.screen = Screen::List(ListScreenState::new());
            }
            _ => return Ok(Did::Ignored),
        },
    }
    Ok(Did::Used)
}

fn handle_generator(app: &mut App, code: KeyCode) -> Result<Did> {
    let clip_dur = app.clipboard_clear_duration();
    let Screen::Generator(state) = &mut app.screen else {
        return Ok(Did::Ignored);
    };
    match code {
        KeyCode::Esc | KeyCode::Char('q') => {
            app.screen = Screen::List(ListScreenState::new());
        }
        KeyCode::Tab => state.cycle_format(),
        KeyCode::Char(' ') | KeyCode::Char('r') => state.regenerate(),
        KeyCode::Char('+') | KeyCode::Char('=') => state.inc_length(),
        KeyCode::Char('-') | KeyCode::Char('_') => state.dec_length(),
        KeyCode::Char('l') => state.toggle_lower(),
        KeyCode::Char('u') => state.toggle_upper(),
        KeyCode::Char('d') => state.toggle_digits(),
        KeyCode::Char('s') => state.toggle_symbols(),
        KeyCode::Char('y') => {
            copy_secret(&state.current, clip_dur)?;
            state.status = Some(format!("copied (clears in {}s)", clip_dur.as_secs()));
        }
        _ => return Ok(Did::Ignored),
    }
    Ok(Did::Used)
}

enum SettingsEffect {
    Ignored,
    None,
    Back,
    ChangePassword { current: String, new: String },
    SaveIdleLock(u64),
    SaveClipboardClear(u64),
    AddCategory(String),
    DeleteCategory(String),
}

fn handle_settings(app: &mut App, code: KeyCode, mods: KeyModifiers) -> Result<Did> {
    let layout = app.layout.clone();
    let session_key = app.session.as_ref().map(|s| s.key.clone());
    let idle_secs = app.vault.settings.idle_lock_secs;
    let clip_secs = app.vault.settings.clipboard_clear_secs;
    let vault_path_str = app.layout.db.display().to_string();
    let category_count = app.vault.settings.custom_categories.len();
    let categories_snapshot = app.vault.settings.custom_categories.clone();
    let refusal = app.replica_refusal();

    let effect: SettingsEffect = {
        let Screen::Settings(state) = &mut app.screen else {
            return Ok(Did::Ignored);
        };
        let view = state.view.clone();
        match view {
            SettingsView::Menu { mut cursor } => match code {
                KeyCode::Esc | KeyCode::Char('q') => SettingsEffect::Back,
                KeyCode::Up | KeyCode::Char('k') => {
                    cursor = cursor.saturating_sub(1);
                    state.view = SettingsView::Menu { cursor };
                    SettingsEffect::None
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if cursor + 1 < MENU_ITEMS.len() {
                        cursor += 1;
                    }
                    state.view = SettingsView::Menu { cursor };
                    SettingsEffect::None
                }
                KeyCode::Enter => {
                    state.status = None;
                    match cursor {
                        // A replica: the password, timeouts and categories
                        // are the master's.
                        0..=3 if refusal.is_some() => state.status = refusal.clone(),
                        0 => state.view = SettingsView::ChangePassword(PasswordChangeState::new()),
                        1 => {
                            state.view = SettingsView::EditTimeout(TimeoutEditState {
                                which: WhichTimeout::IdleLock,
                                value: idle_secs.to_string(),
                                error: None,
                            });
                        }
                        2 => {
                            state.view = SettingsView::EditTimeout(TimeoutEditState {
                                which: WhichTimeout::ClipboardClear,
                                value: clip_secs.to_string(),
                                error: None,
                            });
                        }
                        3 => {
                            state.view =
                                SettingsView::ManageCategories(ManageCategoriesState::default());
                        }
                        4 => {
                            state.status = Some(format!(
                                "the vault is {vault_path_str}; to use it on another machine, copy vault.db and vault.key there and run yoink adopt"
                            ));
                        }
                        _ => {}
                    }
                    SettingsEffect::None
                }
                _ => SettingsEffect::Ignored,
            },
            SettingsView::ChangePassword(mut pw_state) => match code {
                KeyCode::Esc => {
                    state.view = SettingsView::Menu { cursor: 0 };
                    SettingsEffect::None
                }
                KeyCode::Enter => match pw_state.step {
                    PasswordStep::Current => {
                        let fits = session::key_from_password(&layout, &pw_state.current)
                            .ok()
                            .is_some_and(|k| Some(&k) == session_key.as_ref());
                        if !fits {
                            pw_state.error = Some("current password is wrong".into());
                            pw_state.current.clear();
                        } else {
                            pw_state.step = PasswordStep::New;
                            pw_state.error = None;
                        }
                        state.view = SettingsView::ChangePassword(pw_state);
                        SettingsEffect::None
                    }
                    PasswordStep::New => {
                        if pw_state.new.len() < 8 {
                            pw_state.error = Some("new password must be at least 8 chars".into());
                        } else {
                            pw_state.step = PasswordStep::Confirm;
                            pw_state.error = None;
                        }
                        state.view = SettingsView::ChangePassword(pw_state);
                        SettingsEffect::None
                    }
                    PasswordStep::Confirm => {
                        if pw_state.new != pw_state.confirm {
                            pw_state.error = Some("passwords did not match".into());
                            pw_state.confirm.clear();
                            state.view = SettingsView::ChangePassword(pw_state);
                            SettingsEffect::None
                        } else {
                            SettingsEffect::ChangePassword {
                                current: pw_state.current.clone(),
                                new: pw_state.new.clone(),
                            }
                        }
                    }
                },
                KeyCode::Backspace => {
                    pw_state.current_field_mut().pop();
                    state.view = SettingsView::ChangePassword(pw_state);
                    SettingsEffect::None
                }
                KeyCode::Char(c) if !mods.contains(KeyModifiers::CONTROL) => {
                    pw_state.current_field_mut().push(c);
                    state.view = SettingsView::ChangePassword(pw_state);
                    SettingsEffect::None
                }
                _ => SettingsEffect::Ignored,
            },
            SettingsView::EditTimeout(mut t_state) => match code {
                KeyCode::Esc => {
                    state.view = SettingsView::Menu { cursor: 0 };
                    SettingsEffect::None
                }
                KeyCode::Enter => match t_state.value.parse::<u64>() {
                    Ok(v) if (10..=86_400).contains(&v) => match t_state.which {
                        WhichTimeout::IdleLock => SettingsEffect::SaveIdleLock(v),
                        WhichTimeout::ClipboardClear => SettingsEffect::SaveClipboardClear(v),
                    },
                    _ => {
                        t_state.error = Some("enter an integer between 10 and 86400".into());
                        state.view = SettingsView::EditTimeout(t_state);
                        SettingsEffect::None
                    }
                },
                KeyCode::Backspace => {
                    t_state.value.pop();
                    state.view = SettingsView::EditTimeout(t_state);
                    SettingsEffect::None
                }
                KeyCode::Char(c) if c.is_ascii_digit() => {
                    t_state.value.push(c);
                    state.view = SettingsView::EditTimeout(t_state);
                    SettingsEffect::None
                }
                _ => SettingsEffect::Ignored,
            },
            SettingsView::ManageCategories(mut m_state) => {
                let overlay = m_state.overlay.clone();
                match overlay {
                    Some(CategoryOverlay::Add { mut input, .. }) => match code {
                        KeyCode::Esc => {
                            m_state.overlay = None;
                            state.view = SettingsView::ManageCategories(m_state);
                            SettingsEffect::None
                        }
                        KeyCode::Enter => {
                            let trimmed = input.trim().to_string();
                            if trimmed.is_empty() {
                                m_state.overlay = Some(CategoryOverlay::Add {
                                    input,
                                    error: Some("name cannot be empty".into()),
                                });
                                state.view = SettingsView::ManageCategories(m_state);
                                SettingsEffect::None
                            } else if yoink_core::model::Settings::is_builtin_name(&trimmed) {
                                m_state.overlay = Some(CategoryOverlay::Add {
                                    input,
                                    error: Some("name collides with a built-in category".into()),
                                });
                                state.view = SettingsView::ManageCategories(m_state);
                                SettingsEffect::None
                            } else if categories_snapshot
                                .iter()
                                .any(|c| c.eq_ignore_ascii_case(&trimmed))
                            {
                                m_state.overlay = Some(CategoryOverlay::Add {
                                    input,
                                    error: Some("category already exists".into()),
                                });
                                state.view = SettingsView::ManageCategories(m_state);
                                SettingsEffect::None
                            } else {
                                SettingsEffect::AddCategory(trimmed)
                            }
                        }
                        KeyCode::Backspace => {
                            input.pop();
                            m_state.overlay = Some(CategoryOverlay::Add { input, error: None });
                            state.view = SettingsView::ManageCategories(m_state);
                            SettingsEffect::None
                        }
                        KeyCode::Char(c) if !mods.contains(KeyModifiers::CONTROL) => {
                            input.push(c);
                            m_state.overlay = Some(CategoryOverlay::Add { input, error: None });
                            state.view = SettingsView::ManageCategories(m_state);
                            SettingsEffect::None
                        }
                        _ => SettingsEffect::Ignored,
                    },
                    Some(CategoryOverlay::Delete { name }) => match code {
                        KeyCode::Char('y') => SettingsEffect::DeleteCategory(name),
                        KeyCode::Char('n') | KeyCode::Esc => {
                            m_state.overlay = None;
                            state.view = SettingsView::ManageCategories(m_state);
                            SettingsEffect::None
                        }
                        _ => SettingsEffect::Ignored,
                    },
                    None => match code {
                        KeyCode::Esc | KeyCode::Char('q') => {
                            state.view = SettingsView::Menu { cursor: 0 };
                            SettingsEffect::None
                        }
                        KeyCode::Up | KeyCode::Char('k') => {
                            m_state.cursor = m_state.cursor.saturating_sub(1);
                            state.view = SettingsView::ManageCategories(m_state);
                            SettingsEffect::None
                        }
                        KeyCode::Down | KeyCode::Char('j') => {
                            if m_state.cursor + 1 < category_count {
                                m_state.cursor += 1;
                            }
                            state.view = SettingsView::ManageCategories(m_state);
                            SettingsEffect::None
                        }
                        KeyCode::Char('a') => {
                            m_state.overlay = Some(CategoryOverlay::Add {
                                input: String::new(),
                                error: None,
                            });
                            state.view = SettingsView::ManageCategories(m_state);
                            SettingsEffect::None
                        }
                        KeyCode::Char('d') => {
                            if let Some(name) = categories_snapshot.get(m_state.cursor) {
                                m_state.overlay =
                                    Some(CategoryOverlay::Delete { name: name.clone() });
                                state.view = SettingsView::ManageCategories(m_state);
                            }
                            SettingsEffect::None
                        }
                        _ => SettingsEffect::Ignored,
                    },
                }
            }
        }
    };

    match effect {
        SettingsEffect::Ignored => return Ok(Did::Ignored),
        SettingsEffect::None => {}
        SettingsEffect::Back => {
            app.screen = Screen::List(ListScreenState::new());
        }
        SettingsEffect::ChangePassword { current, new } => {
            let done = ops::change_password(&app.layout, &current, &new);
            if let Screen::Settings(state) = &mut app.screen {
                state.view = SettingsView::Menu { cursor: 0 };
                state.status = Some(match done {
                    Ok(()) => "transfer password changed (vault.key re-wrapped)".into(),
                    Err(e) => format!("the transfer password was not changed: {e}"),
                });
            }
        }
        SettingsEffect::SaveIdleLock(v) => {
            app.vault.settings.idle_lock_secs = v;
            app.save_settings()?;
            if let Screen::Settings(state) = &mut app.screen {
                state.view = SettingsView::Menu { cursor: 0 };
                state.status = Some(format!("idle auto-lock set to {v}s"));
            }
        }
        SettingsEffect::SaveClipboardClear(v) => {
            app.vault.settings.clipboard_clear_secs = v;
            app.save_settings()?;
            if let Screen::Settings(state) = &mut app.screen {
                state.view = SettingsView::Menu { cursor: 0 };
                state.status = Some(format!("clipboard clear set to {v}s"));
            }
        }
        SettingsEffect::AddCategory(name) => {
            app.vault.settings.custom_categories.push(name.clone());
            app.save_settings()?;
            if let Screen::Settings(state) = &mut app.screen {
                if let SettingsView::ManageCategories(m_state) = &mut state.view {
                    m_state.overlay = None;
                }
                state.status = Some(format!("added category \"{name}\""));
            }
        }
        SettingsEffect::DeleteCategory(name) => {
            let in_use = app.vault.entries.iter().any(
                |e| matches!(&e.category, yoink_core::model::Category::Custom(n) if n == &name),
            );
            if in_use {
                if let Screen::Settings(state) = &mut app.screen {
                    if let SettingsView::ManageCategories(m_state) = &mut state.view {
                        m_state.overlay = None;
                    }
                    state.status = Some(format!("can't delete \"{name}\" — entries still use it"));
                }
            } else {
                app.vault.settings.custom_categories.retain(|c| c != &name);
                app.save_settings()?;
                if let Screen::Settings(state) = &mut app.screen {
                    if let SettingsView::ManageCategories(m_state) = &mut state.view {
                        m_state.overlay = None;
                        if m_state.cursor > 0 {
                            m_state.cursor -= 1;
                        }
                    }
                    state.status = Some(format!("removed category \"{name}\""));
                }
            }
        }
    }
    Ok(Did::Used)
}

fn expand_tilde(s: &str) -> std::path::PathBuf {
    if let Some(stripped) = s.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return std::path::PathBuf::from(home).join(stripped);
    }
    std::path::PathBuf::from(s)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use std::cell::Cell;
    use std::path::Path;
    use yoink_core::key::Keystore;

    thread_local! {
        /// The TUI's copies on this test thread (`copy_secret`).
        pub(crate) static COPIES: Cell<usize> = const { Cell::new(0) };
    }

    /// A scratch data folder with the 1.2.0 fixture vault, on a scratch
    /// test keystore (never the login keychain).
    fn legacy_layout(root: &Path) -> Layout {
        let dir = root.join("data");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(root.join("keystore")).unwrap();
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../yoink-core/tests/fixtures/vault-1.2.0.yoink"),
            dir.join(crate::storage::LEGACY_FILE),
        )
        .unwrap();
        let mut l = Layout::at_in(&klug_paths::System, dir).unwrap();
        l.keyring.store = Keystore::TestDir(root.join("keystore"));
        l
    }

    fn type_in(app: &mut App, text: &str) {
        for c in text.chars() {
            handle_unlock(app, KeyCode::Char(c)).unwrap();
        }
        handle_unlock(app, KeyCode::Enter).unwrap();
    }

    fn unlock_state(app: &App) -> &UnlockState {
        match &app.screen {
            Screen::Unlock(s) => s,
            _ => panic!("not the unlock screen"),
        }
    }

    fn screen_text(app: &App) -> String {
        let mut t = Terminal::new(TestBackend::new(110, 16)).unwrap();
        t.draw(|f| crate::ui::unlock::render(f, f.area(), unlock_state(app), 0))
            .unwrap();
        let buf = t.backend().buffer();
        buf.content().iter().map(|c| c.symbol()).collect()
    }

    /// An empty scratch data folder on a scratch test keystore that is
    /// never asked.
    fn scratch_layout(root: &Path) -> Layout {
        let dir = root.join("data");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(root.join("keystore")).unwrap();
        let mut l = Layout::at_in(&klug_paths::System, dir).unwrap();
        l.keyring.store = Keystore::TestDir(root.join("keystore"));
        l
    }

    /// An empty vault's list (no entries, so nothing secret on screen).
    fn list_app(root: &Path) -> App {
        let mut app = App::new(scratch_layout(root));
        app.screen = Screen::List(ListScreenState::new());
        app
    }

    /// The list over a vault held in memory only (no session: a write is
    /// refused as locked) with two logins and a custom category.
    fn vault_app(layout: &Layout) -> App {
        let mut vault = Vault::new();
        for (t, pw) in [("alpha", "pw-alpha"), ("beta", "pw-beta")] {
            let mut e = Entry::new(Category::Login, t);
            e.password = pw.into();
            vault.add(e);
        }
        vault.settings.custom_categories.push("ssh".into());
        App {
            layout: layout.clone(),
            session: None,
            vault,
            screen: Screen::List(ListScreenState::new()),
            help: None,
            foot_page: 0,
            last_activity: Since::now(),
            puller: Default::default(),
        }
    }

    /// A fresh app in `scope`, its state as a user reaches it.
    fn app_in(layout: &Layout, scope: Scope) -> App {
        let mut app = vault_app(layout);
        let entry = app.vault.entries[0].clone();
        let mut list = ListScreenState::new();
        let manage = |overlay| {
            Screen::Settings(SettingsState {
                view: SettingsView::ManageCategories(ManageCategoriesState { cursor: 0, overlay }),
                status: None,
            })
        };
        let settings = |view| Screen::Settings(SettingsState { view, status: None });
        app.screen = match scope {
            Scope::List => Screen::List(list),
            Scope::ListSearch => {
                list.mode = ListMode::Search;
                Screen::List(list)
            }
            Scope::Popup => {
                list.open_detail(entry.id);
                Screen::List(list)
            }
            Scope::Picker => {
                list.open_picker(app.vault.settings.available_categories());
                Screen::List(list)
            }
            Scope::Delete => {
                list.open_delete(entry.id, entry.title.clone());
                Screen::List(list)
            }
            Scope::Insert => Screen::Detail(DetailState::for_edit(&entry)),
            Scope::Normal => {
                let mut d = DetailState::for_edit(&entry);
                d.edit_mode = DetailEditMode::Normal;
                Screen::Detail(d)
            }
            Scope::Generator => Screen::Generator(GeneratorState::new()),
            Scope::Settings => Screen::Settings(SettingsState::new()),
            Scope::SettingsPassword => {
                settings(SettingsView::ChangePassword(PasswordChangeState::new()))
            }
            Scope::SettingsTimeout => settings(SettingsView::EditTimeout(TimeoutEditState {
                which: WhichTimeout::IdleLock,
                value: "300".into(),
                error: None,
            })),
            Scope::Categories => manage(None),
            Scope::CategoryAdd => manage(Some(CategoryOverlay::Add {
                input: String::new(),
                error: None,
            })),
            Scope::CategoryDelete => manage(Some(CategoryOverlay::Delete { name: "ssh".into() })),
            Scope::FirstRun => Screen::FirstRun(FirstRunState::new("scratch".into())),
            Scope::FirstRunNew => {
                let mut s = FirstRunState::new("scratch".into());
                s.step = FirstRunStep::CreateNew(CreateState::new());
                Screen::FirstRun(s)
            }
            Scope::FirstRunAdopt => {
                let mut s = FirstRunState::new("scratch".into());
                s.step = FirstRunStep::AdoptExisting(AdoptState::default());
                Screen::FirstRun(s)
            }
            Scope::Unlock => Screen::Unlock(UnlockState::new(UnlockMode::Password {
                why: "test".into(),
                store: false,
            })),
            Scope::Help => {
                app.help = Some(HelpView::open(Scope::List));
                Screen::List(list)
            }
        };
        assert_eq!(current_scope(&app), scope);
        app
    }

    fn press(app: &mut App, code: KeyCode) {
        assert_ne!(
            handle_key(app, code, KeyModifiers::NONE).unwrap(),
            Did::Quit,
            "quit"
        );
    }

    fn type_keys(app: &mut App, text: &str) {
        for c in text.chars() {
            press(app, KeyCode::Char(c));
        }
    }

    /// The whole screen as text, one line per row, trailing blanks cut.
    fn picture(app: &mut App, w: u16, h: u16) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| draw(f, app)).unwrap();
        let buf = t.backend().buffer();
        buf.content()
            .chunks(w as usize)
            .map(|row| {
                let line: String = row.iter().map(|c| c.symbol()).collect();
                line.trim_end().to_string() + "\n"
            })
            .collect()
    }

    /// The bottom row of the screen.
    fn last_line(app: &mut App, w: u16, h: u16) -> String {
        picture(app, w, h).lines().last().unwrap_or("").to_string()
    }

    fn list_mode(app: &App) -> ListMode {
        match &app.screen {
            Screen::List(s) => s.mode,
            _ => panic!("not the list"),
        }
    }

    fn help_view(app: &App) -> &HelpView {
        app.help.as_ref().expect("the help is open")
    }

    /// A table key as crossterm sends it.
    fn key_of(name: &str) -> (KeyCode, KeyModifiers) {
        let none = KeyModifiers::NONE;
        if let Some(c) = name.strip_prefix("ctrl+") {
            return (
                KeyCode::Char(c.chars().next().unwrap()),
                KeyModifiers::CONTROL,
            );
        }
        let code = match name {
            "Space" => KeyCode::Char(' '),
            "Enter" => KeyCode::Enter,
            "Esc" => KeyCode::Esc,
            "Tab" => KeyCode::Tab,
            "Shift+Tab" => return (KeyCode::BackTab, KeyModifiers::SHIFT),
            "Backspace" => KeyCode::Backspace,
            "Up" => KeyCode::Up,
            "Down" => KeyCode::Down,
            "Left" => KeyCode::Left,
            "Right" => KeyCode::Right,
            "PageUp" => KeyCode::PageUp,
            "PageDown" => KeyCode::PageDown,
            f if f.starts_with('F') && f.len() > 1 => KeyCode::F(f[1..].parse().unwrap()),
            c if c.chars().count() == 1 => KeyCode::Char(c.chars().next().unwrap()),
            other => panic!("no key for {other}"),
        };
        (code, none)
    }

    /// Every key a handler could be sent: the printable characters, the
    /// named keys, and Ctrl / Alt with letters and the named keys.
    fn every_key() -> Vec<(KeyCode, KeyModifiers)> {
        let named = [
            KeyCode::Enter,
            KeyCode::Esc,
            KeyCode::Tab,
            KeyCode::Backspace,
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::Left,
            KeyCode::Right,
            KeyCode::PageUp,
            KeyCode::PageDown,
            KeyCode::Home,
            KeyCode::End,
            KeyCode::Delete,
            KeyCode::Insert,
        ];
        let mut out: Vec<(KeyCode, KeyModifiers)> = (' '..='~')
            .map(|c| (KeyCode::Char(c), KeyModifiers::NONE))
            .collect();
        out.extend(named.iter().map(|k| (*k, KeyModifiers::NONE)));
        out.push((KeyCode::BackTab, KeyModifiers::SHIFT));
        out.extend((1..=12).map(|n| (KeyCode::F(n), KeyModifiers::NONE)));
        for m in [KeyModifiers::CONTROL, KeyModifiers::ALT] {
            out.extend(('a'..='z').map(|c| (KeyCode::Char(c), m)));
            out.extend(named.iter().map(|k| (*k, m)));
        }
        out
    }

    /// What one key does to a fresh app in `scope` (an error is an arm
    /// that ran: a write refused as locked, say).
    fn did(layout: &Layout, scope: Scope, code: KeyCode, mods: KeyModifiers) -> Did {
        let mut app = app_in(layout, scope);
        handle_key(&mut app, code, mods).unwrap_or(Did::Used)
    }

    /// The key table and the handlers agree, both ways: every row's every
    /// key does something in its scope, and every key a handler takes in a
    /// scope has a row there (or is a global key, or is typed text where
    /// the scope types).
    #[test]
    fn the_key_table_and_the_handlers_agree() {
        let root = tempfile::TempDir::new().unwrap();
        let layout = scratch_layout(root.path());
        let mut dead = Vec::new();
        for b in keys::BINDINGS {
            for k in b.keys {
                let (code, mods) = key_of(k);
                if did(&layout, b.scope, code, mods) == Did::Ignored {
                    dead.push(format!("{:?} {k} ({})", b.scope, b.what));
                }
            }
        }
        for (k, _) in keys::GLOBAL {
            let (code, mods) = key_of(k);
            for s in Scope::ALL {
                if did(&layout, s, code, mods) == Did::Ignored {
                    dead.push(format!("{s:?} {k} (global)"));
                }
            }
        }
        assert!(
            dead.is_empty(),
            "rows no handler takes:\n{}",
            dead.join("\n")
        );

        let mut unlisted = Vec::new();
        for s in Scope::ALL {
            for (code, mods) in every_key() {
                if did(&layout, s, code, mods) == Did::Ignored {
                    continue;
                }
                let name = key_name(code, mods).unwrap();
                let typed = s.is_text()
                    && matches!(code, KeyCode::Char(_))
                    && !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
                if !keys::binds(s, &name) && !typed {
                    unlisted.push(format!("{s:?} {name}"));
                }
            }
        }
        assert!(
            unlisted.is_empty(),
            "keys a handler takes with no row:\n{}",
            unlisted.join("\n")
        );
        assert!(
            COPIES.with(|c| c.get()) > 0,
            "y copied, to the test's counter only"
        );
    }

    /// Tab on the list moves to the next entry, as the USERGUIDE always
    /// said (it matched Char('\t'), which crossterm never sends).
    #[test]
    fn tab_moves_to_the_next_entry() {
        let root = tempfile::TempDir::new().unwrap();
        let mut app = app_in(&scratch_layout(root.path()), Scope::List);
        let selected = |app: &App| match &app.screen {
            Screen::List(s) => s.selected_entry,
            _ => panic!("not the list"),
        };
        assert_eq!(selected(&app), 0);
        press(&mut app, KeyCode::Tab);
        assert_eq!(selected(&app), 1);
        press(&mut app, KeyCode::Tab);
        assert_eq!(selected(&app), 1, "stops at the last");
    }

    /// A held Ctrl never types into a field (ctrl+u in INSERT used to type
    /// a `u`); where the table binds it (the search's ctrl+u) it acts.
    #[test]
    fn ctrl_keys_act_only_where_the_table_binds_them() {
        let root = tempfile::TempDir::new().unwrap();
        let layout = scratch_layout(root.path());
        let mut app = app_in(&layout, Scope::Insert);
        let title = |app: &App| match &app.screen {
            Screen::Detail(s) => s.fields[0].value.clone(),
            _ => panic!("not the entry"),
        };
        let before = title(&app);
        let did = handle_key(&mut app, KeyCode::Char('u'), KeyModifiers::CONTROL).unwrap();
        assert_eq!((did, title(&app)), (Did::Ignored, before));

        let mut app = app_in(&layout, Scope::ListSearch);
        type_keys(&mut app, "al");
        handle_key(&mut app, KeyCode::Char('u'), KeyModifiers::CONTROL).unwrap();
        match &app.screen {
            Screen::List(s) => assert_eq!(s.query, ""),
            _ => panic!("not the list"),
        }
    }

    /// `?` on the list opens the help on Here (the list's keys); printable
    /// keys then filter it (and do nothing else: `g` does not open the
    /// generator), Backspace takes one back, Esc clears the filter and
    /// then closes.
    #[test]
    fn question_mark_opens_the_help_and_typing_filters_it() {
        let root = tempfile::TempDir::new().unwrap();
        let mut app = list_app(root.path());
        press(&mut app, KeyCode::Char('?'));
        assert_eq!(app.help, Some(HelpView::open(Scope::List)));
        type_keys(&mut app, "gen?q");
        assert_eq!(help_view(&app).nav.filter, "gen?q");
        assert!(
            matches!(app.screen, Screen::List(_)),
            "keys went to the help"
        );
        press(&mut app, KeyCode::Backspace);
        press(&mut app, KeyCode::Backspace);
        assert_eq!(help_view(&app).nav.filter, "gen");
        press(&mut app, KeyCode::Esc);
        assert!(help_view(&app).nav.filter.is_empty(), "Esc clears first");
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.help, None, "then closes");
        assert!(matches!(app.screen, Screen::List(_)));
        assert_eq!(list_mode(&app), ListMode::Normal);
    }

    /// Where `?` is text (the search, a field in INSERT) it stays text and
    /// F1 opens the help, on that screen's keys; in NORMAL `?` opens it.
    #[test]
    fn question_mark_is_text_where_you_type() {
        let root = tempfile::TempDir::new().unwrap();
        let mut app = list_app(root.path());
        type_keys(&mut app, "/?");
        assert_eq!(app.help, None);
        match &app.screen {
            Screen::List(s) => assert_eq!((s.mode, s.query.as_str()), (ListMode::Search, "?")),
            _ => panic!("not the list"),
        }
        press(&mut app, KeyCode::F(1));
        assert_eq!(help_view(&app).nav.here.as_deref(), Some("List: searching"));
        press(&mut app, KeyCode::F(1));
        assert_eq!(app.help, None, "F1 closes it again");

        app.screen = Screen::Detail(DetailState::for_new(Category::Login));
        press(&mut app, KeyCode::Char('?'));
        assert_eq!(app.help, None);
        match &app.screen {
            Screen::Detail(s) => assert_eq!(s.fields[0].value, "?", "typed into the title"),
            _ => panic!("not the entry"),
        }
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char('?'));
        assert_eq!(help_view(&app).nav.here.as_deref(), Some("Edit: NORMAL"));
    }

    /// The overlay is the shared drill-down: it opens on Here, Right /
    /// Left / Tab switch topic and wrap, typing filters across every topic
    /// and names each hit's topic, Esc clears and then closes. With
    /// KLUG_HELP_PICTURES set, the pictures are written there for review.
    #[test]
    fn the_help_opens_on_here_and_drills_down() {
        let root = tempfile::TempDir::new().unwrap();
        let mut app = app_in(&scratch_layout(root.path()), Scope::Generator);
        press(&mut app, KeyCode::Char('?'));
        let full = picture(&mut app, 120, 40);
        assert!(full.contains("Here: Generator"), "{full}");
        assert!(
            full.contains("next format: password, hex, base64, alnum"),
            "{full}"
        );
        assert!(!full.contains("lock the vault"), "only Here's rows");
        for s in Scope::ALL {
            assert!(
                full.contains(s.title()),
                "{s:?} not whole in the topics\n{full}"
            );
        }
        for t in ["Type", "Shared"] {
            assert!(full.contains(t), "{t} not in the topics\n{full}");
        }
        assert!(full.contains("F1 close"), "the help's own footer\n{full}");

        let topic = |app: &App| {
            let v = help_view(app);
            let vis = v.nav.visible(&v.help);
            vis.topics[vis.topic.unwrap()].title.clone()
        };
        press(&mut app, KeyCode::Right);
        assert_eq!(topic(&app), "Type");
        press(&mut app, KeyCode::Tab);
        assert_eq!(topic(&app), "Shared");
        press(&mut app, KeyCode::Left);
        press(&mut app, KeyCode::Left);
        assert_eq!(topic(&app), "Here: Generator");
        press(&mut app, KeyCode::BackTab);
        assert_eq!(topic(&app), "This help", "wraps to the last");

        type_keys(&mut app, "copy");
        let hits = picture(&mut app, 120, 40);
        for t in ["[List]", "[Entry popup]", "[Generator]"] {
            assert!(hits.contains(t), "{t} not named\n{hits}");
        }
        assert!(!hits.contains("lock the vault"));
        press(&mut app, KeyCode::Esc);
        assert!(app.help.is_some(), "Esc cleared the filter");
        assert_eq!(topic(&app), "This help", "back on its topic");
        type_keys(&mut app, "zzqx");
        assert!(picture(&mut app, 120, 40).contains("nothing matches"));
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.help, None);
        assert!(matches!(app.screen, Screen::Generator(_)));

        // Narrow: the topic is one line over the rows.
        press(&mut app, KeyCode::Char('?'));
        let narrow = picture(&mut app, 60, 24);
        assert!(narrow.contains("< Here: Generator"), "{narrow}");

        if let Some(dir) = std::env::var_os("KLUG_HELP_PICTURES") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("yoink.txt"), &full).unwrap();
            std::fs::write(dir.join("yoink-filtered.txt"), &hits).unwrap();
            std::fs::write(dir.join("yoink-narrow.txt"), &narrow).unwrap();
        }
    }

    /// F2 turns the footer's page; a new scope starts on its first page;
    /// the footer is never wider than the screen and ends in its tail.
    #[test]
    fn f2_pages_the_footer_and_a_new_screen_starts_on_page_one() {
        let root = tempfile::TempDir::new().unwrap();
        let mut app = app_in(&scratch_layout(root.path()), Scope::List);
        let first = last_line(&mut app, 60, 20);
        assert!(
            first.contains("... 1/") && first.ends_with("? keys"),
            "{first}"
        );
        press(&mut app, KeyCode::F(2));
        let second = last_line(&mut app, 60, 20);
        assert!(
            second.contains("... 2/") && second.ends_with("? keys"),
            "{second}"
        );
        assert_ne!(first, second);
        press(&mut app, KeyCode::Char('g'));
        assert_eq!(app.foot_page, 0, "the generator starts on its first page");
        let g = last_line(&mut app, 60, 20);
        assert!(g.ends_with("? keys") && g.chars().count() <= 60, "{g}");
    }

    /// Footers as drawn, for the report: three scopes at 60, 80 and 120.
    /// With KLUG_HELP_PICTURES set they are written there.
    #[test]
    fn footer_pictures() {
        let root = tempfile::TempDir::new().unwrap();
        let layout = scratch_layout(root.path());
        let mut out = String::new();
        for s in [Scope::List, Scope::Insert, Scope::Generator] {
            for w in [60u16, 80, 120] {
                let mut app = app_in(&layout, s);
                let mut seen = Vec::new();
                for _ in 0..4 {
                    let l = last_line(&mut app, w, 20);
                    assert!(l.chars().count() <= w as usize);
                    if seen.contains(&l) {
                        break;
                    }
                    seen.push(l);
                    press(&mut app, KeyCode::F(2));
                }
                for l in seen {
                    out.push_str(&format!("{s:?} {w}: |{l}|\n"));
                }
            }
        }
        if let Some(dir) = std::env::var_os("KLUG_HELP_PICTURES") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("yoink-footers.txt"), &out).unwrap();
        }
    }

    /// The 1.x unlock screen takes the master password twice; two
    /// different answers start over with nothing decrypted or written.
    #[test]
    fn the_1x_unlock_screen_confirms_the_master_password() {
        let root = tempfile::TempDir::new().unwrap();
        let l = legacy_layout(root.path());
        let dir = l.dir.clone();
        let before = std::fs::read(dir.join("vault.yoink")).unwrap();
        let mut app = App::new(l);
        assert!(matches!(
            unlock_state(&app).mode,
            UnlockMode::Migrate { .. }
        ));
        assert!(screen_text(&app).contains("master password (Yoink 1.x)"));

        type_in(&mut app, "fixture-password-1");
        let st = unlock_state(&app);
        assert!(st.first.is_some() && st.password.is_empty() && st.error.is_none());
        assert!(screen_text(&app).contains("confirm the master password"));

        type_in(&mut app, "fixture-password-2");
        let st = unlock_state(&app);
        assert_eq!(st.error.as_deref(), Some(ops::DIFFER));
        assert!(st.first.is_none(), "starts over");
        assert!(screen_text(&app).contains("master password (Yoink 1.x)"));
        assert_eq!(std::fs::read(dir.join("vault.yoink")).unwrap(), before);
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names, ["vault.yoink"], "nothing written");
        assert!(
            std::fs::read_dir(root.path().join("keystore"))
                .unwrap()
                .next()
                .is_none()
        );
    }

    /// An idle lock stored as "never" (any huge value: the settings field
    /// refuses one, a migrated or adopted vault may carry it) still locks
    /// after a day, and a lock lets the vault go.
    #[test]
    fn an_open_vault_locks_after_a_day_idle_whatever_the_setting() {
        let root = tempfile::TempDir::new().unwrap();
        let layout = scratch_layout(root.path());
        let mut app = vault_app(&layout);
        let day = Duration::from_secs(yoink_core::model::MAX_HOLD_SECS);
        app.vault.settings.idle_lock_secs = u64::MAX;
        assert!(!app.idle_too_long_after(day - Duration::from_secs(1)));
        assert!(app.idle_too_long_after(day), "locks at 24 h");
        app.vault.settings.idle_lock_secs = 600;
        assert!(app.idle_too_long_after(Duration::from_secs(600)));
        assert!(!app.idle_too_long_after(Duration::from_secs(599)));
        assert!(!app.idle_too_long());

        app.vault.settings.idle_lock_secs = u64::MAX;
        app.lock();
        assert!(app.vault.entries.is_empty() && app.session.is_none());
        assert!(!app.idle_too_long_after(day * 2), "locked: nothing to lock");
        assert_eq!(
            crate::ui::settings::currently(100_000),
            "currently 100000s, held to 86400s (24 h at most)"
        );
        assert_eq!(crate::ui::settings::currently(300), "currently 300s");
    }

    /// A transfer password half typed on the unlock screen and left there
    /// is forgotten after the idle time; the screen and its mode stay.
    #[test]
    fn a_password_left_typed_on_the_unlock_screen_is_forgotten() {
        let root = tempfile::TempDir::new().unwrap();
        let mut app = App::new(scratch_layout(root.path()));
        app.screen = Screen::Unlock(UnlockState::new(UnlockMode::Password {
            why: "fixture".into(),
            store: false,
        }));
        for c in "fixture-half".chars() {
            handle_unlock(&mut app, KeyCode::Char(c)).unwrap();
        }
        assert_eq!(unlock_state(&app).password, "fixture-half");
        let idle = app.idle_lock_duration();
        assert!(!app.forget_idle_typing(idle - Duration::from_secs(1)));
        assert_eq!(unlock_state(&app).password, "fixture-half");
        assert!(app.forget_idle_typing(idle));
        let st = unlock_state(&app);
        assert!(st.password.is_empty() && st.first.is_none());
        assert!(matches!(st.mode, UnlockMode::Password { .. }));
        assert!(!app.forget_idle_typing(idle * 2), "nothing left to forget");
    }

    /// A replica's TUI: add, delete, edit (from the list and the popup)
    /// and the vault's settings each say where edits happen, and no byte
    /// of vault.db changes; the list's title says whose copy it is.
    #[test]
    fn a_replica_refuses_every_edit_and_shows_as_of() {
        let root = tempfile::TempDir::new().unwrap();
        let layout = scratch_layout(root.path());
        let s = ops::init(&layout, "fixture-password").unwrap();
        let mut e = Entry::new(Category::Login, "alpha");
        e.password = "pw-alpha".into();
        s.store.put(&e).unwrap();
        let key = s.key.clone();
        drop(s);
        yoink_core::store::settle_copy(&layout.db, &key).unwrap();
        let mut c = crate::config::AppConfig::load(&layout.dir).unwrap();
        c.replica_of = Some("megabox".into());
        c.save(&layout.dir).unwrap();
        let mut layout = Layout::at_in(&klug_paths::System, layout.dir.clone()).unwrap();
        layout.keyring.store = Keystore::TestDir(root.path().join("keystore"));
        let before = std::fs::read(&layout.db).unwrap();

        let mut app = App::new(layout.clone());
        assert!(matches!(app.screen, Screen::List(_)), "opened read-only");
        let refused = crate::storage::replica_refusal("megabox", "this edit");
        let status = |app: &App| match &app.screen {
            Screen::List(s) => s.status.clone(),
            Screen::Settings(s) => s.status.clone(),
            _ => None,
        };
        for k in ['a', 'd', 'e'] {
            press(&mut app, KeyCode::Char(k));
            assert!(
                matches!(app.screen, Screen::List(ref s) if s.overlay.is_none()),
                "{k}"
            );
            assert_eq!(status(&app).as_deref(), Some(refused.as_str()), "{k}");
        }
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('e'));
        assert!(matches!(app.screen, Screen::List(ref s) if s.overlay.is_none()));
        assert_eq!(status(&app).as_deref(), Some(refused.as_str()));
        press(&mut app, KeyCode::Char('s'));
        for down in 0..4 {
            let mut a = App::new(layout.clone());
            a.screen = Screen::Settings(SettingsState::new());
            for _ in 0..down {
                press(&mut a, KeyCode::Down);
            }
            press(&mut a, KeyCode::Enter);
            assert!(
                matches!(a.screen, Screen::Settings(ref s) if matches!(s.view, SettingsView::Menu { .. })),
                "menu item {down}"
            );
            assert_eq!(status(&a).as_deref(), Some(refused.as_str()), "item {down}");
        }
        app.screen = Screen::List(ListScreenState::new());
        let pic = picture(&mut app, 120, 10);
        assert!(pic.contains("replica of megabox · as of never"), "{pic}");
        assert!(refused.contains("edits happen on megabox (ssh megabox yoink)"));
        drop(app);
        assert_eq!(
            std::fs::read(&layout.db).unwrap(),
            before,
            "vault.db unchanged"
        );
        assert!(!crate::storage::replica_refusal("megabox:22863", "x").contains("22863"));
    }
}
