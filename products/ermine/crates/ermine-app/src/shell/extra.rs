//! The last batch of qutebrowser commands: `fake-key`, the `rl-*` command-line edits,
//! `cmd-edit`, macros, `click-element`, `save`, `restart`, the `cmd-*` helpers, `report`,
//! `config-clear`, `quit` with `confirm_quit` and `--save`, `devtools-focus`,
//! `completion-item-del`; plus renderer crash recovery and the periodic session autosave.

use super::*;
use crate::ui::CmdlineOp;

impl Shell {
    /// `fake-key [--global] KEYS`: type a key sequence into the page, or feed it to the
    /// shell's own key handling with `--global`.
    pub(super) fn cmd_fake_key(&mut self, keys: &str, global: bool) {
        let seq = match KeySequence::parse(keys) {
            Ok(s) => s,
            Err(e) => return self.error(format!("Invalid key: {e}")),
        };
        if global {
            for info in seq.keys() {
                let ev = ermine_core::keys::KeyEvent::new(info.key, info.modifiers, key_text(info));
                let _ = self
                    .core
                    .modeman
                    .handle_keypress(&ev, false, Instant::now());
                self.process_mode_events();
            }
            return;
        }
        // Keys go to the page as DOM keyboard events (CEF's `send_key_event` reaches no
        // parented view on macOS); printable keys also insert their text into the focused
        // editable element, so forms fill in. The events are synthetic (not `isTrusted`).
        let mut keys_json = Vec::new();
        for info in seq.keys() {
            let text = key_text(info);
            let (key, code) = dom_key(info, &text);
            keys_json.push(serde_json::json!({
                "key": key, "code": code, "text": text,
                "shift": info.modifiers.contains(Modifiers::SHIFT),
                "ctrl": info.modifiers.contains(Modifiers::CTRL),
                "alt": info.modifiers.contains(Modifiers::ALT),
                "meta": info.modifiers.contains(Modifiers::META),
            }));
        }
        let code = format!(
            "(function(keys){{var t=document.activeElement||document.body;\
             function ed(el){{return !!el&&(el.isContentEditable||/^(INPUT|TEXTAREA)$/.test(el.tagName));}}\
             keys.forEach(function(k){{var init={{key:k.key,code:k.code,bubbles:true,cancelable:true,\
             shiftKey:k.shift,ctrlKey:k.ctrl,altKey:k.alt,metaKey:k.meta}};\
             var ok=t.dispatchEvent(new KeyboardEvent('keydown',init));\
             if(ok&&k.text&&!k.ctrl&&!k.meta){{t.dispatchEvent(new KeyboardEvent('keypress',init));\
             if(ed(t)&&k.text.length===1&&k.text>=' ')document.execCommand('insertText',false,k.text);\
             else if(ed(t)&&k.key==='Enter'&&t.tagName==='TEXTAREA')document.execCommand('insertText',false,'\\n');\
             else if(ed(t)&&k.key==='Backspace')document.execCommand('delete');}}\
             t.dispatchEvent(new KeyboardEvent('keyup',init));}});return keys.length;}})({})",
            serde_json::Value::Array(keys_json)
        );
        self.eval_js_result(&code, |s, result| {
            if let Err(e) = result {
                s.error(format!("fake-key: {e}"));
            }
        });
    }

    /// `rl-*`: hand the edit to the chrome, which owns the cursor.
    pub(super) fn cmd_readline(&mut self, name: &str) {
        let op = match name {
            "rl-backward-char" => CmdlineOp::BackwardChar,
            "rl-forward-char" => CmdlineOp::ForwardChar,
            "rl-backward-word" => CmdlineOp::BackwardWord,
            "rl-forward-word" => CmdlineOp::ForwardWord,
            "rl-beginning-of-line" => CmdlineOp::BeginningOfLine,
            "rl-end-of-line" => CmdlineOp::EndOfLine,
            "rl-delete-char" => CmdlineOp::DeleteChar,
            "rl-backward-delete-char" => CmdlineOp::BackwardDeleteChar,
            "rl-kill-line" => CmdlineOp::KillLine,
            "rl-unix-line-discard" => CmdlineOp::UnixLineDiscard,
            "rl-kill-word" => CmdlineOp::KillWord,
            "rl-backward-kill-word" => CmdlineOp::BackwardKillWord,
            "rl-unix-word-rubout" | "rl-rubout" => CmdlineOp::UnixWordRubout,
            "rl-filename-rubout" => CmdlineOp::FilenameRubout,
            "rl-yank" => CmdlineOp::Yank,
            other => return self.error(format!("{other}: not implemented yet")),
        };
        self.state.cmdline_op = Some(op);
        self.request_redraw();
    }

    /// `cmd-edit [--run]`: edit the command line in `editor.command`.
    pub(super) fn cmd_edit(&mut self, run: bool) {
        let text = self.state.cmdline.trim_start_matches(':').to_string();
        let on_update: crate::process::OnEdit = Arc::new(|s, t| {
            let line = t.trim_end_matches('\n').to_string();
            if s.core.modeman.mode == KeyMode::Command {
                s.state.cmdline = format!(":{line}");
                s.state.focus_cmdline = true;
                s.update_completion();
                s.request_redraw();
            }
        });
        let on_done: Option<crate::process::OnEditDone> = run.then(|| {
            Box::new(|s: &mut Shell, ok: bool| {
                if ok && s.core.modeman.mode == KeyMode::Command {
                    s.run_command_line("command-accept", None);
                }
            }) as crate::process::OnEditDone
        });
        self.with_editor_command("cmd-edit", None, move |s, command| {
            if let Err(e) = crate::process::edit_text(
                command,
                &text,
                Some(text.len()),
                true,
                on_update,
                on_done,
            ) {
                s.error(e);
            }
        });
    }

    // --- macros ------------------------------------------------------------------------------

    /// `macro-record [register]`: start recording commands, or stop and store them.
    pub(super) fn cmd_macro_record(&mut self, register: Option<&str>) {
        if let Some((reg, cmds)) = self.macro_recording.take() {
            let n = cmds.len();
            self.macros
                .insert(std::time::Instant::now(), reg.clone(), cmds);
            return self.info(format!(
                "Macro '{reg}' recorded ({n} command{})",
                if n == 1 { "" } else { "s" }
            ));
        }
        match register {
            Some(r) => self.macro_start(r),
            None => {
                // The next key names the register (`record_macro` mode, like qutebrowser).
                self.core
                    .modeman
                    .enter(KeyMode::RecordMacro, "macro-record", true);
                self.process_mode_events();
            }
        }
    }

    pub(super) fn macro_start(&mut self, register: &str) {
        self.macro_recording = Some((register.to_string(), Vec::new()));
        self.info(format!("Recording macro '{register}'..."));
    }

    /// `macro-run [register]` with a count: replay the recorded commands.
    pub(super) fn cmd_macro_run(&mut self, register: Option<&str>, count: Option<usize>) {
        match register {
            Some(r) => self.macro_replay(r, count.unwrap_or(1)),
            None => {
                self.macro_pending_count = count;
                self.core
                    .modeman
                    .enter(KeyMode::RunMacro, "macro-run", true);
                self.process_mode_events();
            }
        }
    }

    pub(super) fn macro_replay(&mut self, register: &str, times: usize) {
        let Some(cmds) = self
            .macros
            .get(std::time::Instant::now(), &register.to_string())
            .cloned()
        else {
            return self.error(format!("No macro recorded in '{register}'!"));
        };
        for _ in 0..times.max(1) {
            for (text, count) in &cmds {
                self.run_command_line(text, *count);
            }
        }
    }

    /// Called for every command line run: remember it while recording.
    pub(super) fn macro_note(&mut self, text: &str, count: Option<usize>) {
        let name = text.split_whitespace().next().unwrap_or("");
        if matches!(name, "macro-record" | "macro-run") {
            return;
        }
        if let Some((_, cmds)) = &mut self.macro_recording {
            cmds.push((text.to_string(), count));
        }
    }

    // --- page commands -----------------------------------------------------------------------

    /// `click-element FILTER [VALUE] [--target normal|tab|tab-bg|window] [--force-event]`:
    /// find the element (`id`, `css`, `position` (`x,y`), `focused`), then click it with
    /// a synthesized mouse click so links open with user activation.
    pub(super) fn cmd_click_element(
        &mut self,
        filter: &str,
        value: Option<&str>,
        target: &str,
        force_event: bool,
    ) {
        let finder = match (filter, value) {
            ("id", Some(v)) => format!(
                "document.getElementById({})",
                serde_json::to_string(v).unwrap_or_default()
            ),
            ("css", Some(v)) => format!(
                "document.querySelector({})",
                serde_json::to_string(v).unwrap_or_default()
            ),
            ("position", Some(v)) => {
                let Some((x, y)) = v.split_once(',') else {
                    return self.error("click-element position: expected x,y".into());
                };
                format!("document.elementFromPoint({}, {})", x.trim(), y.trim())
            }
            ("focused", _) => "document.activeElement".to_string(),
            (other, _) => {
                return self.error(format!(
                    "click-element: unknown filter {other} (id, css, position, focused)"
                ));
            }
        };
        let code = format!(
            "(function(){{var el={finder};if(!el)return null;\
             if({force_event}){{el.click();return 'clicked';}}\
             el.scrollIntoView({{block:'nearest'}});var r=el.getBoundingClientRect();\
             return [r.left+r.width/2, r.top+r.height/2];}})()"
        );
        // Chromium's link-click modifiers; `on_open_urlfrom_tab`/`on_before_popup` open the tab.
        let modifiers: u32 = match target {
            "tab" => super::hints::MOD_NEW_TAB | super::hints::MOD_SHIFT,
            "tab-bg" => super::hints::MOD_NEW_TAB,
            "window" => super::hints::MOD_SHIFT,
            _ => 0,
        };
        self.eval_js_result(&code, move |s, result| match result {
            Ok(serde_json::Value::Array(p)) if p.len() == 2 => {
                let (x, y) = (p[0].as_f64().unwrap_or(0.0), p[1].as_f64().unwrap_or(0.0));
                let Some(tab) = s.current_id() else { return };
                s.synth_mouse(tab, x, y, modifiers, Some(super::hints::Button::Left));
            }
            Ok(serde_json::Value::String(_)) => {}
            Ok(_) => s.error("No element found with this filter!".into()),
            Err(e) => s.error(format!("click-element: {e}")),
        });
    }

    /// `save [what...]`: write the config overrides, marks and the session.
    pub(super) fn cmd_save(&mut self, what: &[String]) {
        let all = what.is_empty();
        let mut saved = Vec::new();
        if all || what.iter().any(|w| w == "config" || w == "key-config") {
            self.persist_config();
            saved.push("config");
        }
        if all || what.iter().any(|w| w == "session") {
            let s = self.snapshot_session();
            match session::save("_autosave", &s) {
                Ok(()) => saved.push("session"),
                Err(e) => return self.error(format!("session: {e}")),
            }
        }
        if all || what.iter().any(|w| w == "cookies") {
            // Write them to disk now (Chromium's own commit may be up to 30 s away).
            crate::cookies::flush();
            saved.push("cookies");
        }
        self.info(format!("Saved {}", saved.join(", ")));
    }

    /// `restart`: save the session, start a fresh Ermine that loads it once this one has
    /// released the profile, and quit.
    pub(super) fn cmd_restart(&mut self) {
        let s = self.snapshot_session();
        if let Err(e) = session::save("_restart", &s) {
            return self.error(format!("restart: cannot save the session: {e}"));
        }
        let Ok(exe) = std::env::current_exe() else {
            return self.error("restart: cannot find the executable".into());
        };
        // `sh` waits for this process to end (at most 30 s: the quit deadline is 3 s and
        // the shutdown guard ends a Chromium that does not shut down after 20 s more,
        // `hang.rs`), so the new one finds the profile free even when the engine was
        // stalled. `--force` because `_restart` is internal; a first `:session-load`
        // replaces the start page (`open_initial_tab`); `--delete` leaves no stale
        // `_restart` behind.
        let script = format!(
            "i=0; while kill -0 {pid} 2>/dev/null && [ $i -lt 150 ]; do sleep 0.2; i=$((i+1)); done; \
             exec {} ':session-load --force --temp --delete _restart'",
            shell_quote(&exe.display().to_string()),
            pid = std::process::id(),
        );
        let mut cmd = std::process::Command::new("sh");
        crate::process::restore_umask(&mut cmd);
        cmd.args(["-c", &script])
            .env("ERMINE_NEW_INSTANCE", "1")
            .env("ERMINE_FOREGROUND", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        // The store key goes along (a pipe through `sh`'s exec): the new process needs no
        // Keychain read of its own, which a build macOS asks about could not do without
        // a dialog.
        let handed = crate::store::key()
            .ok()
            .and_then(|k| crate::store::hand_key(&mut cmd, &crate::ermine_dir(), k).ok());
        let spawned = cmd.spawn();
        drop(handed);
        match spawned {
            Ok(_) => {
                // The new process restores this session, with its session cookies.
                self.restore_next = true;
                self.quit()
            }
            Err(e) => self.error(format!("restart: {e}")),
        }
    }

    /// `cmd-later DURATION COMMAND`: like `later`, with `XhYmZs` durations.
    pub(super) fn cmd_later(&mut self, duration: &str, command: &str) {
        let Some(ms) = parse_duration_ms(duration) else {
            return self.error(format!("Invalid duration: {duration}"));
        };
        if command.is_empty() {
            return self.error("cmd-later: command required".into());
        }
        self.delayed.push((
            Instant::now() + Duration::from_millis(ms),
            command.to_string(),
        ));
    }

    /// `config-clear [--save]`: drop every runtime override (and the saved ones with --save).
    pub(super) fn cmd_config_clear(&mut self, save: bool) {
        let names: Vec<&str> = ermine_core::settings::SETTINGS
            .iter()
            .map(|s| s.name)
            .collect();
        for name in &names {
            self.core.config.unset(name, None, Scope::Temp);
            if save {
                self.core.config.unset(name, None, Scope::Auto);
            }
        }
        self.after_config_change(!save);
        self.info(
            if save {
                "Config reset (autoconfig.toml cleared)"
            } else {
                "Runtime config overrides dropped"
            }
            .into(),
        );
    }

    // --- robustness --------------------------------------------------------------------------

    /// A tab's renderer died: reload it once and say so.
    pub(super) fn renderer_crashed(&mut self, browser: i32, status: &str) {
        let Some((idx, pane)) = self.locate(browser) else {
            return;
        };
        let title = self.tabs[idx].panes()[pane].title.clone();
        self.error(format!(
            "Renderer process for tab {} ({title}) {status}; reloading",
            idx + 1
        ));
        if let Some(b) = &self.tabs[idx].panes()[pane].browser {
            b.reload();
        }
    }

    /// A tab's renderer stopped answering (CEF's `on_render_process_unresponsive`): logged
    /// at a kept level, and the user is asked whether to end it (Chromium's "Page
    /// unresponsive" choice): yes ends the renderer, and the crash reload brings the tab
    /// back; no (or Escape) waits, and Chromium asks again if it stays unresponsive.
    pub(super) fn renderer_unresponsive(&mut self, browser: i32, cb: UnresponsiveProcessCallback) {
        let (place, title) = match self.locate(browser) {
            Some((t, p)) => (
                format!("Tab {}", t + 1),
                self.tabs[t].panes()[p].title.clone(),
            ),
            None => ("A hidden page".to_string(), String::new()),
        };
        tracing::error!("renderer for browser {browser} ({place}) is not responding");
        let fresh = self.unresponsive.insert(browser, cb).is_none();
        if !fresh {
            return;
        }
        let title = if title.is_empty() {
            String::new()
        } else {
            format!(" ({title})")
        };
        self.ask_yesno(
            unresponsive_title(&place, &title),
            false,
            Box::new(move |s, end| {
                let Some(cb) = s.unresponsive.remove(&browser) else {
                    return; // it answered meanwhile
                };
                if end {
                    tracing::error!("renderer for browser {browser}: ended by the user");
                    cb.terminate();
                } else {
                    tracing::info!("renderer for browser {browser}: waiting");
                    cb.wait();
                }
            }),
        );
    }

    /// The renderer answers again: the question goes away.
    pub(super) fn renderer_responsive(&mut self, browser: i32) {
        if self.unresponsive.remove(&browser).is_none() {
            return;
        }
        let place = self
            .locate(browser)
            .map_or("A hidden page".to_string(), |(t, _)| {
                format!("Tab {}", t + 1)
            });
        tracing::error!("renderer for browser {browser} ({place}) is responding again");
        let prefix = unresponsive_head(&place);
        self.prompts.retain(|p| !p.title.starts_with(&prefix));
        if self
            .active_prompt
            .as_ref()
            .is_some_and(|p| p.title.starts_with(&prefix))
        {
            let _ = self
                .core
                .modeman
                .leave(KeyMode::Yesno, "renderer responsive", true);
            self.process_mode_events();
        }
        self.info(format!("{place} is responding again"));
    }

    /// `auto_save.session` with `auto_save.interval`: write `_autosave` when the open
    /// tabs changed since the last write.
    pub(super) fn autosave_tick(&mut self, now: Instant) {
        // Before the first tabs opened (a hidden start that was never shown) there is
        // nothing to save, and an empty `_autosave` would replace the session to restore.
        if !self.core.config.get_bool("auto_save.session")
            || self.quitting
            || !self.initial_tabs_opened
        {
            return;
        }
        let interval =
            Duration::from_millis(self.core.config.get_int("auto_save.interval").max(1000) as u64);
        if now.duration_since(self.last_autosave) < interval {
            return;
        }
        self.last_autosave = now;
        let s = self.snapshot_session();
        let text = session::to_text(&s);
        if text == self.autosave_text {
            return;
        }
        match session::save("_autosave", &s) {
            Ok(()) => self.autosave_text = text,
            Err(e) => tracing::warn!("auto_save.session: {e}"),
        }
    }

    pub(super) fn autosave_deadline(&self) -> Option<Instant> {
        if !self.core.config.get_bool("auto_save.session")
            || self.quitting
            || !self.initial_tabs_opened
        {
            return None;
        }
        let interval =
            Duration::from_millis(self.core.config.get_int("auto_save.interval").max(1000) as u64);
        Some(self.last_autosave + interval)
    }
}

/// DOM `key` and `code` values for a key (`fake-key`).
fn dom_key(info: &ermine_core::keys::KeyInfo, text: &str) -> (String, String) {
    let named = |k: &str| (k.to_string(), k.to_string());
    match info.key {
        Key::RETURN | Key::ENTER => named("Enter"),
        Key::ESCAPE => named("Escape"),
        Key::TAB => named("Tab"),
        Key::BACKSPACE => named("Backspace"),
        Key::DELETE => named("Delete"),
        Key::SPACE => (" ".to_string(), "Space".to_string()),
        Key::LEFT => named("ArrowLeft"),
        Key::RIGHT => named("ArrowRight"),
        Key::UP => named("ArrowUp"),
        Key::DOWN => named("ArrowDown"),
        Key::HOME => named("Home"),
        Key::END => named("End"),
        Key::PAGE_UP => named("PageUp"),
        Key::PAGE_DOWN => named("PageDown"),
        k if (Key::F1.0..=Key::F1.0 + 23).contains(&k.0) => {
            named(&format!("F{}", k.0 - Key::F1.0 + 1))
        }
        k if k.is_printable() => {
            let c = char::from_u32(k.0).unwrap_or(' ');
            let code = if c.is_ascii_alphabetic() {
                format!("Key{}", c.to_ascii_uppercase())
            } else if c.is_ascii_digit() {
                format!("Digit{c}")
            } else {
                String::new()
            };
            (text.to_string(), code)
        }
        _ => (text.to_string(), String::new()),
    }
}

/// The text a key types (for the core key event of `fake-key --global`).
fn key_text(info: &ermine_core::keys::KeyInfo) -> String {
    match info.key {
        Key::SPACE => " ".into(),
        Key::TAB => "\t".into(),
        Key::RETURN | Key::ENTER => "\r".into(),
        Key::ESCAPE => "\u{1b}".into(),
        Key::BACKSPACE => "\u{8}".into(),
        k if k.is_printable() => char::from_u32(k.0)
            .map(|c| {
                if info.modifiers.contains(Modifiers::SHIFT) {
                    c.to_ascii_uppercase()
                } else {
                    c.to_ascii_lowercase()
                }
            })
            .map(String::from)
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// The question for an unresponsive renderer in `place` (`title`: ` (page title)` or
/// empty); every such question for `place` starts with `unresponsive_head(place)`.
fn unresponsive_title(place: &str, title: &str) -> String {
    format!(
        "{}{title}. End it and reload the page? (no: wait)",
        unresponsive_head(place)
    )
}

fn unresponsive_head(place: &str) -> String {
    format!("{place} is not responding")
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// `1h2m3s`, `90s`, `1500` (milliseconds) -> milliseconds.
pub fn parse_duration_ms(s: &str) -> Option<u64> {
    let s = s.trim();
    if let Ok(ms) = s.parse::<u64>() {
        return Some(ms);
    }
    let mut total = 0u64;
    let mut num = String::new();
    let mut any = false;
    for c in s.chars() {
        if c.is_ascii_digit() {
            num.push(c);
            continue;
        }
        let n: u64 = num.parse().ok()?;
        num.clear();
        total += match c {
            'h' => n * 3_600_000,
            'm' => n * 60_000,
            's' => n * 1000,
            _ => return None,
        };
        any = true;
    }
    if !num.is_empty() || !any {
        return None;
    }
    Some(total)
}

impl Shell {
    /// `:quit`, `:close` of the last window, ⌘Q and the window's close button: ask first
    /// when `confirm_quit` says so (qutebrowser's "Really quit?", default yes), save the
    /// session with `--save`, then quit.
    pub(super) fn quit_confirmed(&mut self, save: Option<String>) {
        if self.quitting {
            return self.quit();
        }
        let when = self.core.config.get_str_list("confirm_quit");
        let tabs = self.tabs.len() + self.others.iter().map(|o| o.tabs.len()).sum::<usize>();
        let running = self
            .downloads
            .iter()
            .filter(|d| matches!(d.state, downloads::DlState::Running))
            .count();
        let mut why = Vec::new();
        if when.iter().any(|w| w == "multiple-tabs") && tabs > 1 {
            why.push(format!("{tabs} tabs are open."));
        }
        if when.iter().any(|w| w == "downloads") && running > 0 {
            why.push(if running == 1 {
                "1 download is running.".to_string()
            } else {
                format!("{running} downloads are running.")
            });
        }
        let then = move |s: &mut Shell| {
            if let Some(name) = save {
                let snapshot = s.snapshot_session();
                if let Err(e) = session::save(&name, &snapshot) {
                    s.error(format!("Error while saving session: {e}"));
                }
            }
            s.quit();
        };
        if why.is_empty() && !when.iter().any(|w| w == "always") {
            return then(self);
        }
        let title = if why.is_empty() {
            "Really quit?".to_string()
        } else {
            format!("Really quit? {}", why.join(" "))
        };
        self.ask_yesno(
            title,
            true,
            Box::new(move |s, yes| {
                if yes {
                    then(s)
                }
            }),
        );
    }

    /// `quit [--save] [SESSION]`: the session name `--save` writes (`session.default_name`
    /// unless given).
    pub(super) fn cmd_quit(&mut self, save: bool, session: Option<&str>) {
        let name = match (save, session) {
            (_, Some(n)) if !session::valid_name(n) => {
                return self.error(format!("Invalid session name: {n}"));
            }
            (true, Some(n)) => Some(n.to_string()),
            (true, None) => Some(self.default_session_name()),
            (false, Some(_)) => {
                return self.error("Session name given without --save!".into());
            }
            (false, None) => None,
        };
        self.quit_confirmed(name);
    }

    /// `devtools-focus` (`wIf`): bring the open DevTools window to the front. Alloy style
    /// opens DevTools as a window of its own, which keeps the keyboard until it is left.
    pub(super) fn cmd_devtools_focus(&mut self) {
        match self.host() {
            Some(h) if h.has_dev_tools() != 0 => {
                // CEF focuses the DevTools browser that is already open for this one.
                h.show_dev_tools(None, None, None, None);
            }
            _ => self.error("No DevTools open for this page (wi opens them)".into()),
        }
    }

    /// `completion-item-del` (`<Ctrl-d>` in the command line): forget the focused item: a
    /// history entry, a quickmark, a bookmark, or close an open tab.
    pub(super) fn cmd_completion_item_del(&mut self) {
        let picked = self.completion.as_ref().and_then(|c| {
            let (ci, ii) = c.selected?;
            let cat = c.categories.get(ci)?;
            Some((cat.name.clone(), cat.items.get(ii)?.clone()))
        });
        let Some((category, item)) = picked else {
            return self.error("No item selected!".into());
        };
        let quoted = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
        match category.as_str() {
            "History" => {
                self.history.delete(&item.text);
                self.info(format!("Deleted {} from the history", item.text));
            }
            "Quickmarks" => {
                // The `open` completion lists the URL with the name as description, the
                // `quickmark-load` one the name.
                let name = if self.urlmarks.quickmarks.get(&item.text).is_ok() {
                    item.text.clone()
                } else {
                    item.desc.clone()
                };
                self.run_command_line(&format!("quickmark-del {}", quoted(&name)), None);
            }
            "Bookmarks" => {
                self.run_command_line(&format!("bookmark-del {}", quoted(&item.text)), None)
            }
            "Tabs" => match item.text.parse::<usize>() {
                Ok(n) if n >= 1 => {
                    self.close_tab(n - 1, false);
                }
                _ => return self.error("Cannot delete this item.".into()),
            },
            _ => return self.error("Cannot delete this item.".into()),
        }
        self.update_completion();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(parse_duration_ms("1500"), Some(1500));
        assert_eq!(parse_duration_ms("2s"), Some(2000));
        assert_eq!(parse_duration_ms("1h2m3s"), Some(3_723_000));
        assert_eq!(parse_duration_ms("3m"), Some(180_000));
        assert_eq!(parse_duration_ms("x"), None);
        assert_eq!(parse_duration_ms("2x"), None);
        assert_eq!(parse_duration_ms("2s1"), None);
        assert_eq!(shell_quote("a'b"), "'a'\\''b'");
    }
}
