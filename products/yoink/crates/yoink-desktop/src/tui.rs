use crate::{
    clipboard,
    keys::{self, Scope},
    ops,
    session::{self, NoKey, Session, Via},
    storage::{Layout, State},
    ui::{
        detail::{DetailState, EditMode as DetailEditMode, Mode as DetailMode},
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
use std::time::{Duration, Instant};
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
    last_activity: Instant,
}

impl App {
    fn new(layout: Layout) -> Self {
        let mut app = Self {
            layout,
            session: None,
            vault: Vault::new(),
            screen: Screen::Unlock(UnlockState::new(UnlockMode::Keystore)),
            help: None,
            last_activity: Instant::now(),
        };
        app.start();
        app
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
        self.last_activity = Instant::now();
    }

    fn idle_too_long(&self) -> bool {
        !matches!(self.screen, Screen::Unlock(_))
            && self.last_activity.elapsed() >= self.idle_lock_duration()
    }

    fn idle_lock_duration(&self) -> Duration {
        Duration::from_secs(self.vault.settings.idle_lock_secs.max(30))
    }

    fn clipboard_clear_duration(&self) -> Duration {
        Duration::from_secs(self.vault.settings.clipboard_clear_secs.max(1))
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
        terminal.draw(|f| draw(f, &mut app))?;

        if app.idle_too_long() {
            app.lock();
            continue;
        }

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

        let exit = handle_key(&mut app, key.code, key.modifiers)?;
        if exit {
            return Ok(());
        }
    }
}

/// The screen, and the help over it when open.
fn draw(f: &mut ratatui::Frame, app: &mut App) {
    let area = f.area();
    match &mut app.screen {
        Screen::FirstRun(s) => crate::ui::first_run::render(f, area, s),
        Screen::Unlock(s) => crate::ui::unlock::render(f, area, s),
        Screen::List(s) => crate::ui::list::render(f, area, &app.vault, s),
        Screen::Detail(s) => crate::ui::detail::render(f, area, s),
        Screen::Generator(s) => crate::ui::generator::render(f, area, s),
        Screen::Settings(s) => {
            let vault_path = app.layout.db.display().to_string();
            let ctx = crate::ui::settings::MenuContext {
                idle_secs: app.vault.settings.idle_lock_secs,
                clip_secs: app.vault.settings.clipboard_clear_secs,
                vault_path: &vault_path,
                custom_category_count: app.vault.settings.custom_categories.len(),
                custom_categories: &app.vault.settings.custom_categories,
            };
            crate::ui::settings::render(f, area, s, ctx);
        }
    }
    if let Some(view) = &mut app.help {
        crate::ui::help::render(f, area, &keys::help(), view);
    }
}

/// Which rows of the key table apply on `screen`; none on the first-run
/// and unlock screens, which are not in it.
fn key_scope(screen: &Screen) -> Option<Scope> {
    match screen {
        Screen::FirstRun(_) | Screen::Unlock(_) => None,
        Screen::List(s) => Some(s.scope()),
        Screen::Detail(s) => Some(s.scope()),
        Screen::Generator(_) => Some(Scope::Generator),
        Screen::Settings(s) => Some(s.scope()),
    }
}

fn handle_key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> Result<bool> {
    if let Some(view) = &mut app.help {
        if handle_help(view, code, mods) {
            app.help = None;
        }
        return Ok(false);
    }
    // `?` opens the help where the table binds it: never where it is text
    // (a search, a field).
    if code == KeyCode::Char('?')
        && !mods.contains(KeyModifiers::CONTROL)
        && key_scope(&app.screen).is_some_and(|s| keys::binds(s, "?"))
    {
        app.help = Some(HelpView::default());
        return Ok(false);
    }
    match &mut app.screen {
        Screen::FirstRun(_) => handle_first_run(app, code, mods),
        Screen::Unlock(_) => handle_unlock(app, code),
        Screen::List(_) => handle_list(app, code, mods),
        Screen::Detail(_) => handle_detail(app, code, mods),
        Screen::Generator(_) => handle_generator(app, code),
        Screen::Settings(_) => handle_settings(app, code, mods),
    }
}

/// A key while the help is open: printable keys filter it, Backspace
/// takes one back, the arrows scroll, Esc clears the filter and then
/// closes. True to close.
fn handle_help(view: &mut HelpView, code: KeyCode, mods: KeyModifiers) -> bool {
    match code {
        KeyCode::Esc => return view.escape(),
        KeyCode::Backspace => view.pop(),
        KeyCode::Down => view.down(1),
        KeyCode::Up => view.up(1),
        KeyCode::PageDown => view.down(10),
        KeyCode::PageUp => view.up(10),
        KeyCode::Char(c) if !mods.contains(KeyModifiers::CONTROL) => view.push(c),
        _ => {}
    }
    false
}

fn handle_first_run(app: &mut App, code: KeyCode, mods: KeyModifiers) -> Result<bool> {
    enum Effect {
        None,
        Quit,
        CreateVault(String),
        AdoptVault(std::path::PathBuf),
    }

    let effect = {
        let Screen::FirstRun(state) = &mut app.screen else {
            return Ok(false);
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
                _ => Effect::None,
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
                _ => Effect::None,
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
                _ => Effect::None,
            },
        }
    };

    match effect {
        Effect::None => Ok(false),
        Effect::Quit => Ok(true),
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
            Ok(false)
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
            Ok(false)
        }
    }
}

fn handle_unlock(app: &mut App, code: KeyCode) -> Result<bool> {
    let Screen::Unlock(state) = &mut app.screen else {
        return Ok(false);
    };
    match code {
        KeyCode::Esc => return Ok(true),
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
                        return Ok(false);
                    }
                    Some(first) if *first != password => {
                        state.error = Some(ops::DIFFER.to_string());
                        return Ok(false);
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
        _ => {}
    }
    Ok(false)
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

fn handle_list(app: &mut App, code: KeyCode, mods: KeyModifiers) -> Result<bool> {
    // Handle overlays first.
    if let Screen::List(state) = &mut app.screen
        && let Some(overlay) = state.overlay.clone()
    {
        return handle_list_overlay(app, code, overlay);
    }

    let clip_dur = app.clipboard_clear_duration();
    let available_categories = app.vault.settings.available_categories();

    let Screen::List(state) = &mut app.screen else {
        return Ok(false);
    };
    let mode = state.mode;
    let visible = state.visible(&app.vault);
    let visible_len = visible.len();
    let selected_id = visible.get(state.selected_entry).map(|e| e.id);
    let selected_title = visible.get(state.selected_entry).map(|e| e.title.clone());

    match mode {
        ListMode::Normal => match code {
            KeyCode::Esc | KeyCode::Char('q') => return Ok(true),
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
                    clipboard::copy_with_autoclear(&entry.password, clip_dur)?;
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
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Char('\t') => {
                state.move_down(visible_len)
            }
            KeyCode::Up | KeyCode::Char('k') => state.move_up(),
            _ => {}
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
            _ => {}
        },
    }
    Ok(false)
}

fn handle_list_overlay(app: &mut App, code: KeyCode, overlay: ListOverlay) -> Result<bool> {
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
            _ => {}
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
            _ => {}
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
                    let pw = entry.password.clone();
                    let title = entry.title.clone();
                    clipboard::copy_with_autoclear(&pw, clip_dur)?;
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
                if let Some(entry) = app.vault.get(id) {
                    let next = Screen::Detail(DetailState::for_edit(entry));
                    app.screen = next;
                }
            }
            _ => {}
        },
    }
    Ok(false)
}

fn handle_detail(app: &mut App, code: KeyCode, _mods: KeyModifiers) -> Result<bool> {
    let clip_dur = app.clipboard_clear_duration();
    let Screen::Detail(state) = &mut app.screen else {
        return Ok(false);
    };
    match state.mode {
        DetailMode::View => match code {
            KeyCode::Esc | KeyCode::Char('q') => {
                app.screen = Screen::List(ListScreenState::new());
            }
            KeyCode::Char('e') => {
                state.mode = DetailMode::Edit;
                state.edit_mode = DetailEditMode::Insert;
            }
            KeyCode::Char('y') => {
                let pw = state
                    .fields
                    .iter()
                    .find(|f| f.label == "password")
                    .map(|f| f.value.clone());
                if let Some(pw) = pw {
                    clipboard::copy_with_autoclear(&pw, clip_dur)?;
                    state.status = Some(format!("copied (clears in {}s)", clip_dur.as_secs()));
                }
            }
            _ => {}
        },
        DetailMode::Edit => match state.edit_mode {
            DetailEditMode::Insert => match code {
                KeyCode::Esc => state.edit_mode = DetailEditMode::Normal,
                KeyCode::Tab | KeyCode::Down => state.move_down(),
                KeyCode::Up | KeyCode::BackTab => state.move_up(),
                KeyCode::Backspace => state.pop_char(),
                KeyCode::Char(c) => state.push_char(c),
                _ => {}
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
                KeyCode::Char('r') if state.current_is_secret() => state.toggle_reveal(),
                KeyCode::Char('g') if state.current_is_secret() => {
                    let pw = gen_lib::generate(Spec::default());
                    state.set_current(pw);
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
                _ => {}
            },
        },
    }
    Ok(false)
}

fn handle_generator(app: &mut App, code: KeyCode) -> Result<bool> {
    let clip_dur = app.clipboard_clear_duration();
    let Screen::Generator(state) = &mut app.screen else {
        return Ok(false);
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
            clipboard::copy_with_autoclear(&state.current, clip_dur)?;
            state.status = Some(format!("copied (clears in {}s)", clip_dur.as_secs()));
        }
        _ => {}
    }
    Ok(false)
}

enum SettingsEffect {
    None,
    Back,
    ChangePassword { current: String, new: String },
    SaveIdleLock(u64),
    SaveClipboardClear(u64),
    AddCategory(String),
    DeleteCategory(String),
}

fn handle_settings(app: &mut App, code: KeyCode, mods: KeyModifiers) -> Result<bool> {
    let layout = app.layout.clone();
    let session_key = app.session.as_ref().map(|s| s.key.clone());
    let idle_secs = app.vault.settings.idle_lock_secs;
    let clip_secs = app.vault.settings.clipboard_clear_secs;
    let vault_path_str = app.layout.db.display().to_string();
    let category_count = app.vault.settings.custom_categories.len();
    let categories_snapshot = app.vault.settings.custom_categories.clone();

    let effect: SettingsEffect = {
        let Screen::Settings(state) = &mut app.screen else {
            return Ok(false);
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
                _ => SettingsEffect::None,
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
                _ => SettingsEffect::None,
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
                _ => SettingsEffect::None,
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
                        _ => SettingsEffect::None,
                    },
                    Some(CategoryOverlay::Delete { name }) => match code {
                        KeyCode::Char('y') => SettingsEffect::DeleteCategory(name),
                        KeyCode::Char('n') | KeyCode::Esc => {
                            m_state.overlay = None;
                            state.view = SettingsView::ManageCategories(m_state);
                            SettingsEffect::None
                        }
                        _ => SettingsEffect::None,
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
                        _ => SettingsEffect::None,
                    },
                }
            }
        }
    };

    match effect {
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
    Ok(false)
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
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use std::path::Path;
    use yoink_core::key::Keystore;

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
        t.draw(|f| crate::ui::unlock::render(f, f.area(), unlock_state(app)))
            .unwrap();
        let buf = t.backend().buffer();
        buf.content().iter().map(|c| c.symbol()).collect()
    }

    /// An empty vault's list (no entries, so nothing secret on screen), on
    /// a scratch test keystore that is never asked.
    fn list_app(root: &Path) -> App {
        let dir = root.join("data");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(root.join("keystore")).unwrap();
        let mut l = Layout::at_in(&klug_paths::System, dir).unwrap();
        l.keyring.store = Keystore::TestDir(root.join("keystore"));
        let mut app = App::new(l);
        app.screen = Screen::List(ListScreenState::new());
        app
    }

    fn press(app: &mut App, code: KeyCode) {
        assert!(!handle_key(app, code, KeyModifiers::NONE).unwrap(), "quit");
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

    fn list_mode(app: &App) -> ListMode {
        match &app.screen {
            Screen::List(s) => s.mode,
            _ => panic!("not the list"),
        }
    }

    /// `?` on the list opens the help; printable keys then filter it
    /// (and do nothing else: `g` does not open the generator), Backspace
    /// takes one back, Esc clears the filter and then closes.
    #[test]
    fn question_mark_opens_the_help_and_typing_filters_it() {
        let root = tempfile::TempDir::new().unwrap();
        let mut app = list_app(root.path());
        press(&mut app, KeyCode::Char('?'));
        assert_eq!(app.help, Some(HelpView::default()));
        type_keys(&mut app, "gen?q");
        assert_eq!(app.help.as_ref().unwrap().query, "gen?q");
        assert!(
            matches!(app.screen, Screen::List(_)),
            "keys went to the help"
        );
        press(&mut app, KeyCode::Backspace);
        press(&mut app, KeyCode::Backspace);
        assert_eq!(app.help.as_ref().unwrap().query, "gen");
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.help, Some(HelpView::default()), "Esc clears first");
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.help, None, "then closes");
        assert!(matches!(app.screen, Screen::List(_)));
        assert_eq!(list_mode(&app), ListMode::Normal);
    }

    /// Where `?` is text (the search, a field in INSERT) it stays text;
    /// in NORMAL it opens the help.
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

        app.screen = Screen::Detail(DetailState::for_new(Category::Login));
        press(&mut app, KeyCode::Char('?'));
        assert_eq!(app.help, None);
        match &app.screen {
            Screen::Detail(s) => assert_eq!(s.fields[0].value, "?", "typed into the title"),
            _ => panic!("not the entry"),
        }
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char('?'));
        assert!(app.help.is_some(), "NORMAL: the help");
    }

    /// The help drawn over the list, narrowed through the overlay's own
    /// filter: one word keeps its rows, a second narrows further, nonsense
    /// leaves nothing. With KLUG_HELP_PICTURES set, the pictures are
    /// written there for review.
    #[test]
    fn the_help_picture_and_its_filter() {
        let root = tempfile::TempDir::new().unwrap();
        let mut app = list_app(root.path());
        press(&mut app, KeyCode::Char('?'));
        let full = picture(&mut app, 100, 72);
        let at = |s: &str| full.find(s).unwrap_or_else(|| panic!("{s} not in\n{full}"));
        assert!(at("Type") < at("Shared keys") && at("Shared keys") < at("Yoink keys"));
        for s in [
            "search entries",
            "this help (type to filter)",
            "Edit: NORMAL",
            "Generator",
        ] {
            at(s);
        }
        assert!(full.contains("? help"), "the list's footer names it");

        type_keys(&mut app, "generator");
        let one = picture(&mut app, 100, 72);
        assert!(one.contains("the password generator") && one.contains("a new one"));
        assert!(!one.contains("lock the vault"));
        type_keys(&mut app, " copy");
        let two = picture(&mut app, 100, 72);
        assert!(two.contains("copy it"));
        assert!(!two.contains("a new one") && !two.contains("the password generator"));
        press(&mut app, KeyCode::Esc);
        type_keys(&mut app, "zzqx");
        assert!(picture(&mut app, 100, 72).contains("nothing matches"));

        if let Some(dir) = std::env::var_os("KLUG_HELP_PICTURES") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("yoink.txt"), &full).unwrap();
            std::fs::write(dir.join("yoink-filtered.txt"), &one).unwrap();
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
}
