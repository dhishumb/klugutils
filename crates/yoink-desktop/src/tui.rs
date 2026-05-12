use crate::{
    clipboard,
    storage::FilesystemStorage,
    ui::{
        detail::{DetailState, EditMode as DetailEditMode, Mode as DetailMode},
        first_run::{
            AdoptState, CreateState, CreateStep, FirstRunState, FirstRunStep,
            MENU_ITEMS as FIRST_RUN_MENU_ITEMS,
        },
        generator::GeneratorState,
        list::{ListMode, ListOverlay, ListScreenState},
        settings::{
            CategoryOverlay, ManageCategoriesState, PasswordChangeState, PasswordStep,
            SettingsState, SettingsView, TimeoutEditState, VaultLocationState, WhichTimeout,
            MENU_ITEMS,
        },
        unlock::UnlockState,
    },
};
use yoink_core::{
    generator::{self as gen_lib, Spec},
    model::{Category, Vault},
    storage::VaultReader,
    vault, Error, Result,
};
use crossterm::{
    event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{backend::CrosstermBackend, Terminal};
use std::io::{self, Stdout};
use std::time::{Duration, Instant};

enum Screen {
    FirstRun(FirstRunState),
    Unlock(UnlockState),
    List(ListScreenState),
    Detail(DetailState),
    Generator(GeneratorState),
    Settings(SettingsState),
}

struct App {
    storage: FilesystemStorage,
    password: Option<String>,
    vault: Vault,
    screen: Screen,
    last_activity: Instant,
}

impl App {
    fn new(storage: FilesystemStorage) -> Self {
        let screen = if storage.exists() {
            Screen::Unlock(UnlockState::new())
        } else {
            Screen::FirstRun(FirstRunState::new(storage.vault.display().to_string()))
        };
        Self {
            storage,
            password: None,
            vault: Vault::new(),
            screen,
            last_activity: Instant::now(),
        }
    }

    fn lock(&mut self) {
        self.password = None;
        self.vault = Vault::new();
        self.screen = Screen::Unlock(UnlockState::new());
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

    fn save_vault(&self) -> Result<()> {
        let pw = self.password.as_deref().ok_or(Error::BadPassword)?;
        vault::save(&self.storage, &self.vault, pw.as_bytes())
    }

    fn save_vault_with(&self, password: &str) -> Result<()> {
        vault::save(&self.storage, &self.vault, password.as_bytes())
    }
}

pub fn run(storage: FilesystemStorage) -> Result<()> {
    // No vault? Don't error — drop into the first-run screen instead.
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let result = run_loop(&mut terminal, storage);

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen, DisableMouseCapture)?;
    terminal.show_cursor()?;

    result
}

fn run_loop(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    storage: FilesystemStorage,
) -> Result<()> {
    let mut app = App::new(storage);

    loop {
        terminal.draw(|f| {
            let area = f.area();
            match &mut app.screen {
                Screen::FirstRun(s) => crate::ui::first_run::render(f, area, s),
                Screen::Unlock(s) => crate::ui::unlock::render(f, area, s),
                Screen::List(s) => crate::ui::list::render(f, area, &app.vault, s),
                Screen::Detail(s) => crate::ui::detail::render(f, area, s),
                Screen::Generator(s) => crate::ui::generator::render(f, area, s),
                Screen::Settings(s) => {
                    let vault_path = app.storage.vault.display().to_string();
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
        })?;

        if app.idle_too_long() {
            app.lock();
            continue;
        }

        if !event::poll(Duration::from_millis(250))? {
            continue;
        }
        let Event::Key(key) = event::read()? else { continue };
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

fn handle_key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> Result<bool> {
    match &mut app.screen {
        Screen::FirstRun(_) => handle_first_run(app, code, mods),
        Screen::Unlock(_) => handle_unlock(app, code),
        Screen::List(_) => handle_list(app, code, mods),
        Screen::Detail(_) => handle_detail(app, code, mods),
        Screen::Generator(_) => handle_generator(app, code),
        Screen::Settings(_) => handle_settings(app, code, mods),
    }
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
                            cs.error = Some("master password must be at least 8 chars".into());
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
            vault::init(&app.storage, password.as_bytes())?;
            app.vault = vault::load(&app.storage, password.as_bytes())?;
            app.password = Some(password);
            app.screen = Screen::List(ListScreenState::new());
            Ok(false)
        }
        Effect::AdoptVault(path) => match validate_and_adopt(app, path) {
            Ok(()) => Ok(false),
            Err(e) => {
                if let Screen::FirstRun(state) = &mut app.screen {
                    if let FirstRunStep::AdoptExisting(a) = &mut state.step {
                        a.error = Some(e.to_string());
                    }
                }
                Ok(false)
            }
        },
    }
}

/// Validate that `path` looks like a yoink vault, point the running app
/// at it, and persist the override to `config.toml`. The unlock screen
/// (which we transition to on success) handles password entry.
fn validate_and_adopt(app: &mut App, path: std::path::PathBuf) -> Result<()> {
    use std::fs;
    use std::io::Read;

    if !path.exists() {
        return Err(Error::Msg(format!("no file at {}", path.display())));
    }
    if path.is_dir() {
        return Err(Error::Msg("path points to a directory, not a vault file".into()));
    }
    let mut header = [0u8; 8];
    let mut f = fs::File::open(&path)?;
    f.read_exact(&mut header).map_err(|_| Error::BadFormat)?;
    if &header != yoink_core::crypto::MAGIC {
        return Err(Error::Msg("file is not a yoink vault (wrong magic bytes)".into()));
    }

    app.storage = FilesystemStorage::from_vault_path(path.clone());
    let cfg = crate::config::AppConfig { vault_path: Some(path) };
    cfg.save()?;
    app.screen = Screen::Unlock(UnlockState::new());
    Ok(())
}

fn handle_unlock(app: &mut App, code: KeyCode) -> Result<bool> {
    let Screen::Unlock(state) = &mut app.screen else {
        return Ok(false);
    };
    match code {
        KeyCode::Esc => return Ok(true),
        KeyCode::Enter => match vault::load(&app.storage, state.password.as_bytes()) {
            Ok(v) => {
                app.vault = v;
                app.password = Some(std::mem::take(&mut state.password));
                app.screen = Screen::List(ListScreenState::new());
            }
            Err(Error::BadPassword) => {
                state.attempts += 1;
                state.password.clear();
                state.error = Some(format!("wrong password (try #{})", state.attempts));
            }
            Err(e) => state.error = Some(e.to_string()),
        },
        KeyCode::Backspace => {
            state.password.pop();
        }
        KeyCode::Char(c) => state.password.push(c),
        _ => {}
    }
    Ok(false)
}

fn handle_list(app: &mut App, code: KeyCode, mods: KeyModifiers) -> Result<bool> {
    // Handle overlays first.
    if let Screen::List(state) = &mut app.screen {
        if let Some(overlay) = state.overlay.clone() {
            return handle_list_overlay(app, code, overlay);
        }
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
    let selected_title = visible
        .get(state.selected_entry)
        .map(|e| e.title.clone());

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
                if let Some(id) = selected_id {
                    if let Some(entry) = app.vault.get(id) {
                        app.screen = Screen::Detail(DetailState::for_edit(entry));
                    }
                }
            }
            KeyCode::Enter => {
                if let Some(id) = selected_id {
                    state.open_detail(id);
                }
            }
            KeyCode::Char('y') => {
                if let Some(id) = selected_id {
                    if let Some(entry) = app.vault.get(id) {
                        clipboard::copy_with_autoclear(&entry.password, clip_dur)?;
                        state.status = Some(format!(
                            "copied {} (clears in {}s)",
                            entry.title,
                            clip_dur.as_secs()
                        ));
                    }
                }
            }
            KeyCode::Char('S') | KeyCode::Char('s') => {
                app.screen = Screen::Settings(SettingsState::new());
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Char('\t') => state.move_down(visible_len),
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
        ListOverlay::Picker { mut selected, options } => {
            match code {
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
            }
        }
        ListOverlay::Delete { id, .. } => match code {
            KeyCode::Char('y') => {
                app.vault.remove(id);
                app.save_vault()?;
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
                    if new {
                        app.vault.add(entry);
                    } else if let Some(existing) = app.vault.get_mut(id) {
                        *existing = entry;
                    }
                    app.save_vault()?;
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
    ChangePassword(String),
    SaveIdleLock(u64),
    SaveClipboardClear(u64),
    SaveVaultLocation(std::path::PathBuf),
    AddCategory(String),
    DeleteCategory(String),
}

fn handle_settings(app: &mut App, code: KeyCode, mods: KeyModifiers) -> Result<bool> {
    let current_password = app.password.clone().unwrap_or_default();
    let idle_secs = app.vault.settings.idle_lock_secs;
    let clip_secs = app.vault.settings.clipboard_clear_secs;
    let vault_path_str = app.storage.vault.display().to_string();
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
                            state.view = SettingsView::ManageCategories(
                                ManageCategoriesState::default(),
                            );
                        }
                        4 => {
                            state.view = SettingsView::EditVaultLocation(VaultLocationState {
                                value: vault_path_str.clone(),
                                error: None,
                            });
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
                        if pw_state.current != current_password {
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
                            SettingsEffect::ChangePassword(pw_state.new.clone())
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
            SettingsView::EditVaultLocation(mut v_state) => match code {
                KeyCode::Esc => {
                    state.view = SettingsView::Menu { cursor: 0 };
                    SettingsEffect::None
                }
                KeyCode::Enter => {
                    let trimmed = v_state.value.trim();
                    if trimmed.is_empty() {
                        v_state.error = Some("path cannot be empty".into());
                        state.view = SettingsView::EditVaultLocation(v_state);
                        SettingsEffect::None
                    } else {
                        let expanded = expand_tilde(trimmed);
                        SettingsEffect::SaveVaultLocation(expanded)
                    }
                }
                KeyCode::Backspace => {
                    v_state.value.pop();
                    state.view = SettingsView::EditVaultLocation(v_state);
                    SettingsEffect::None
                }
                KeyCode::Char(c) if !mods.contains(KeyModifiers::CONTROL) => {
                    v_state.value.push(c);
                    state.view = SettingsView::EditVaultLocation(v_state);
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
                                m_state.overlay = Some(CategoryOverlay::Delete {
                                    name: name.clone(),
                                });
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
        SettingsEffect::ChangePassword(new_pw) => {
            app.save_vault_with(&new_pw)?;
            app.password = Some(new_pw);
            if let Screen::Settings(state) = &mut app.screen {
                state.view = SettingsView::Menu { cursor: 0 };
                state.status = Some("master password updated".into());
            }
        }
        SettingsEffect::SaveIdleLock(v) => {
            app.vault.settings.idle_lock_secs = v;
            app.save_vault()?;
            if let Screen::Settings(state) = &mut app.screen {
                state.view = SettingsView::Menu { cursor: 0 };
                state.status = Some(format!("idle auto-lock set to {v}s"));
            }
        }
        SettingsEffect::SaveClipboardClear(v) => {
            app.vault.settings.clipboard_clear_secs = v;
            app.save_vault()?;
            if let Screen::Settings(state) = &mut app.screen {
                state.view = SettingsView::Menu { cursor: 0 };
                state.status = Some(format!("clipboard clear set to {v}s"));
            }
        }
        SettingsEffect::SaveVaultLocation(new_path) => match relocate_vault(app, new_path) {
            Ok(displayed) => {
                if let Screen::Settings(state) = &mut app.screen {
                    state.view = SettingsView::Menu { cursor: 0 };
                    state.status = Some(format!("vault location: {displayed}"));
                }
            }
            Err(e) => {
                if let Screen::Settings(state) = &mut app.screen {
                    if let SettingsView::EditVaultLocation(v_state) = &mut state.view {
                        v_state.error = Some(e.to_string());
                    } else {
                        state.status = Some(format!("could not relocate vault: {e}"));
                    }
                }
            }
        },
        SettingsEffect::AddCategory(name) => {
            app.vault.settings.custom_categories.push(name.clone());
            app.save_vault()?;
            if let Screen::Settings(state) = &mut app.screen {
                if let SettingsView::ManageCategories(m_state) = &mut state.view {
                    m_state.overlay = None;
                }
                state.status = Some(format!("added category \"{name}\""));
            }
        }
        SettingsEffect::DeleteCategory(name) => {
            let in_use = app
                .vault
                .entries
                .iter()
                .any(|e| matches!(&e.category, yoink_core::model::Category::Custom(n) if n == &name));
            if in_use {
                if let Screen::Settings(state) = &mut app.screen {
                    if let SettingsView::ManageCategories(m_state) = &mut state.view {
                        m_state.overlay = None;
                    }
                    state.status =
                        Some(format!("can't delete \"{name}\" — entries still use it"));
                }
            } else {
                app.vault.settings.custom_categories.retain(|c| c != &name);
                app.save_vault()?;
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
    if let Some(stripped) = s.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return std::path::PathBuf::from(home).join(stripped);
        }
    }
    std::path::PathBuf::from(s)
}

/// Move the vault file (and its backup) to a new path, update the in-memory
/// `Paths`, and persist the new location to `AppConfig`.
///
/// Same-filesystem only — `fs::rename` will return EXDEV across filesystems
/// and we surface that as an error rather than risk a partial copy.
fn relocate_vault(app: &mut App, new_path: std::path::PathBuf) -> Result<String> {
    use std::fs;

    if new_path == app.storage.vault {
        return Ok(new_path.display().to_string());
    }
    if let Some(parent) = new_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    if new_path.exists() {
        return Err(Error::Msg(format!(
            "destination {} already exists",
            new_path.display()
        )));
    }

    let new_storage = FilesystemStorage::from_vault_path(new_path.clone());

    if app.storage.vault.exists() {
        fs::rename(&app.storage.vault, &new_storage.vault)?;
    }
    if app.storage.backup.exists() {
        // Best-effort backup rename; if it fails we don't roll back the main file.
        let _ = fs::rename(&app.storage.backup, &new_storage.backup);
    }

    app.storage = new_storage;

    let cfg = crate::config::AppConfig { vault_path: Some(new_path.clone()) };
    cfg.save()?;

    Ok(new_path.display().to_string())
}
