//! `:spawn` (plain, `--userscript`, `--detach`), the external editor commands
//! (`edit-text`, `edit-url`, `config-edit`) and the hint targets that use them. Process
//! handling lives in `crate::process`; this file supplies the shell state (URL, title,
//! page dumps, hint element) and runs the resulting commands.

use super::*;
use crate::process::{self, Report};
use ermine_core::hints::HintElem;
use std::sync::Arc;

const EDITOR_JS: &str = include_str!("../js/editor.js");

impl Shell {
    pub(super) fn cmd_spawn(&mut self, inv: &Invocation) {
        let args = &inv.args;
        if args.flag("userscript") && args.flag("detach") {
            return self.error("spawn: Only one of -u/-d can be given!".into());
        }
        let Some(cmdline) = args.pos(0) else {
            return self.error("spawn: cmdline is required".into());
        };
        let words = ermine_core::split::split(cmdline, false);
        if words.is_empty() {
            return self.error("spawn: empty command".into());
        }
        let (url, title) = (self.state.url.clone(), self.state.title.clone());
        let expanded = match ermine_core::command::replace_variables(&words[1..], |name| {
            Self::resolve_variable(&url, &title, name)
        }) {
            Ok(a) => a,
            Err(e) => return self.error(format!("spawn: {e}")),
        };
        let cmd = words[0].clone();
        let report = Report {
            verbose: args.flag("verbose"),
            output_messages: args.flag("output-messages"),
            output: args.flag("output"),
        };
        if args.flag("userscript") {
            let mut env = vec![("QUTE_MODE".to_string(), "command".to_string())];
            if let Some(c) = inv.count {
                env.push(("QUTE_COUNT".into(), c.to_string()));
            }
            env.push(("QUTE_URL".into(), url));
            self.run_userscript(&cmd, expanded, env, report);
            return;
        }
        let cmd = process::expand_user(&cmd);
        if args.flag("detach") {
            if let Err(e) = process::start_detached(&cmd, &expanded) {
                self.error(format!("Error while spawning command: {e}"));
            }
            return;
        }
        if let Err(e) = process::start(process::Spec {
            what: "command",
            cmd,
            args: expanded,
            env: Vec::new(),
            report,
            on_exit: None,
        }) {
            self.error(e);
        }
    }

    /// Common `QUTE_*` environment for userscripts (qutebrowser names, so existing scripts
    /// run unchanged).
    fn userscript_env(&self) -> Vec<(String, String)> {
        let dir = crate::ermine_dir().to_string_lossy().into_owned();
        let download_dir = match self.core.config.get("downloads.location.directory") {
            Value::Str(s) if !s.is_empty() => process::expand_user(&s),
            _ => format!("{}/Downloads", std::env::var("HOME").unwrap_or_default()),
        };
        vec![
            ("QUTE_USER_AGENT".into(), self.user_agent()),
            ("QUTE_CONFIG_DIR".into(), dir.clone()),
            ("QUTE_DATA_DIR".into(), dir),
            ("QUTE_DOWNLOAD_DIR".into(), download_dir),
            ("QUTE_COMMANDLINE_TEXT".into(), self.state.cmdline.clone()),
            ("QUTE_VERSION".into(), crate::VERSION.to_string()),
            ("ERMINE_VERSION".into(), crate::VERSION.to_string()),
        ]
    }

    /// The configured user agent, with qutebrowser's placeholders filled for CEF.
    pub(super) fn user_agent(&self) -> String {
        let template = self.core.config.get_string("content.headers.user_agent");
        let os_info = if cfg!(target_os = "macos") {
            "Macintosh; Intel Mac OS X 10_15_7"
        } else {
            "X11; Linux x86_64"
        };
        let chrome = format!("{}.0.0.0", cef::sys::CHROME_VERSION_MAJOR);
        template
            .replace("{os_info}", os_info)
            .replace("{webkit_version}", "537.36")
            .replace("{upstream_browser_key}", "Chrome")
            .replace("{upstream_browser_version}", &chrome)
            .replace("{upstream_browser_version_short}", &chrome)
            .replace("{qt_key}", "")
            .replace("{qt_version}", "")
            .replace("{qutebrowser_version}", crate::VERSION)
    }

    /// Dump the page (HTML, text, selection), then start the userscript with the FIFO.
    fn run_userscript(
        &mut self,
        cmd: &str,
        args: Vec<String>,
        mut env: Vec<(String, String)>,
        report: Report,
    ) {
        let path = match process::find_userscript(cmd) {
            Ok(p) => p,
            Err(e) => return self.error(e),
        };
        env.extend(self.userscript_env());
        let dump = "(function(){var s=window.getSelection?String(window.getSelection()):'';\
                    return {html: document.documentElement ? document.documentElement.outerHTML : '',\
                    text: document.body ? document.body.innerText : '', selection: s};})()";
        self.eval_js_result(dump, move |s, result| {
            let (html, text, selection) = match result {
                Ok(v) => (
                    v["html"].as_str().unwrap_or("").to_string(),
                    v["text"].as_str().unwrap_or("").to_string(),
                    v["selection"].as_str().unwrap_or("").to_string(),
                ),
                Err(e) => {
                    tracing::warn!("userscript: page dump failed: {e}");
                    (String::new(), String::new(), String::new())
                }
            };
            if !selection.is_empty() && !env.iter().any(|(k, _)| k == "QUTE_SELECTED_TEXT") {
                env.push(("QUTE_SELECTED_TEXT".into(), selection));
            }
            if let Err(e) = process::run_userscript(&path, args, env, html, text, report) {
                s.error(e);
            }
        });
    }

    /// Hint target `spawn`: `:spawn` with `{hint-url}` filled in. The hint arguments are one
    /// string (`:hint` has `maxsplit=2`), joined unquoted as qutebrowser does, so `:spawn`
    /// splits them again.
    pub(super) fn hint_spawn(&mut self, args: &[String]) {
        self.run_command_line(&format!("spawn {}", args.join(" ")), None);
    }

    /// Hint target `userscript`: `QUTE_MODE=hints` with the element's text, HTML and URL.
    pub(super) fn hint_userscript(
        &mut self,
        tab: i32,
        elem: &HintElem,
        frame: &super::hints::InFrame,
        args: &[String],
    ) {
        let words = ermine_core::split::split(&args.join(" "), false);
        let Some((cmd, rest)) = words.split_first() else {
            return self.error("hint userscript: script name is required".into());
        };
        let cmd = cmd.clone();
        let rest = rest.to_vec();
        let mut env = vec![
            ("QUTE_MODE".to_string(), "hints".to_string()),
            ("QUTE_SELECTED_TEXT".to_string(), elem.text.clone()),
        ];
        if let Some(url) = &elem.url {
            env.push(("QUTE_URL".into(), url.clone()));
        }
        // The element's own document: the page's, or its frame's of another origin.
        let (doc, id) = match frame {
            Some((doc, local)) => (doc.clone(), *local),
            None => (Doc::default(), elem.id),
        };
        let code = format!("{}\n__ermine_hints.html({id})", super::hints::HINTS_JS);
        self.world_eval(tab, &doc, &code, Eval::VALUE, move |s, result| {
            if let Ok(serde_json::Value::String(html)) = result {
                env.push(("QUTE_SELECTED_HTML".into(), html));
            }
            s.run_userscript(&cmd, rest, env, Report::default());
        });
    }

    /// Run `then` with the editor argv for `what` (`config-edit`, `edit-text`, `edit-url`,
    /// `cmd-edit`) on `file`: `editor.command`, or, while it is qutebrowser's `gvim`
    /// default, `$VISUAL`/`$EDITOR` and the other fallbacks of
    /// `ermine_core::editor::resolve`; when there is none, the error (it names the command,
    /// what was tried and what to set) goes to the statusbar. On Linux the default asks
    /// other programs (`ply ls --json`, `xdg-mime`): that runs on a thread, each program
    /// bounded, so a hung one never stops the browser, and `then` runs on the main thread
    /// once it is known.
    pub(super) fn with_editor_command(
        &mut self,
        what: &'static str,
        file: Option<std::path::PathBuf>,
        then: impl FnOnce(&mut Shell, Vec<String>) + Send + 'static,
    ) {
        let configured = self.core.config.get_str_list("editor.command");
        let env = process::editor_env();
        let done = move |s: &mut Shell, resolved: Result<Vec<String>, String>| match resolved {
            Ok(command) => then(s, command),
            Err(e) => s.error(format!("{what}: {e}")),
        };
        if env.macos || !ermine_core::editor::is_default(&configured) {
            let resolved = ermine_core::editor::resolve(&configured, &env, &process::which);
            tracing::debug!(?configured, ?env, ?resolved, "editor");
            return done(self, resolved);
        }
        let spawned = std::thread::Builder::new()
            .name("editor-lookup".into())
            .spawn(move || {
                let resolved =
                    process::resolve_editor_with_lookups(&configured, env, file.as_deref());
                super::call_on_main(move |s| done(s, resolved));
            });
        if let Err(e) = spawned {
            self.error(format!("{what}: {e}"));
        }
    }

    /// `edit-text`: the focused field's value goes to the editor; saves write it back.
    pub(super) fn cmd_edit_text(&mut self) {
        let code = format!("{EDITOR_JS}\n__ermine_editor.get()");
        self.eval_js_result(&code, |s, result| {
            let v = match result {
                Ok(v) => v,
                Err(e) => return s.error(format!("edit-text: {e}")),
            };
            if v["focused"].as_bool() != Some(true) {
                return s.error("No element focused!".into());
            }
            if v["editable"].as_bool() != Some(true) {
                return s.error("Focused element is not editable!".into());
            }
            let text = v["value"].as_str().unwrap_or("").to_string();
            let caret = v["caret"].as_u64().map(|c| c as usize);
            let tab = s.current_id();
            let on_update: process::OnEdit = Arc::new(move |s: &mut Shell, text: String| {
                let Some(tab) = tab else { return };
                let code = format!(
                    "{EDITOR_JS}\n__ermine_editor.set({})",
                    serde_json::to_string(&text).unwrap_or_default()
                );
                s.eval_js_result_in(tab, &code, |s, result| {
                    if let Ok(serde_json::Value::String(r)) = result
                        && r == "vanished"
                    {
                        s.error("Element vanished while editing!".into());
                    }
                });
            });
            let remove = s.core.config.get_bool("editor.remove_file");
            s.with_editor_command("edit-text", None, move |s, command| {
                if let Err(e) = process::edit_text(command, &text, caret, remove, on_update, None) {
                    s.error(e);
                }
            });
        });
    }

    /// `edit-url`: edit a URL in the editor and open it if it changed.
    pub(super) fn cmd_edit_url(&mut self, args: &ermine_core::command::ParsedArgs) {
        let url = match args.pos(0) {
            Some(u) => self.fuzzy_url(u),
            None => self.state.url.clone(),
        };
        let (bg, tab, window, private, related) = (
            args.flag("bg"),
            args.flag("tab"),
            args.flag("window"),
            args.flag("private"),
            args.flag("related"),
        );
        let old = url.clone();
        let on_update: process::OnEdit = Arc::new(move |s: &mut Shell, text: String| {
            let new = text.trim().to_string();
            if new.is_empty() || new == old {
                return;
            }
            let flags = [
                (bg, "--bg"),
                (tab, "--tab"),
                (window, "--window"),
                (private, "--private"),
                (related, "--related"),
            ]
            .iter()
            .filter(|(on, _)| *on)
            .map(|(_, f)| *f)
            .collect::<Vec<_>>()
            .join(" ");
            s.run_command_line(&format!("open {flags} {new}"), None);
        });
        let remove = self.core.config.get_bool("editor.remove_file");
        self.with_editor_command("edit-url", None, move |s, command| {
            if let Err(e) = process::edit_text(command, &url, None, remove, on_update, None) {
                s.error(e);
            }
        });
    }

    /// `config-edit`: open `config.toml` in the editor; re-source on save unless `--no-source`.
    pub(super) fn cmd_config_edit(&mut self, no_source: bool) {
        let path = crate::ermine_dir().join("config.toml");
        if !path.exists()
            && let Err(e) = std::fs::write(&path, crate::config_template())
        {
            return self.error(format!(
                "config-edit: cannot create {}: {e}",
                path.display()
            ));
        }
        let initial = std::fs::read_to_string(&path).unwrap_or_default();
        let on_update: process::OnEdit = Arc::new(move |s: &mut Shell, _text: String| {
            if !no_source {
                s.run_command_line("config-source", None);
            }
        });
        self.with_editor_command("config-edit", Some(path.clone()), move |s, command| {
            if let Err(e) =
                process::edit_file(command, path, None, &initial, false, on_update, None)
            {
                s.error(e);
            }
        });
    }

    /// `:spawn --output`: keep the output and show `ermine://spawn-output` in a new tab.
    pub fn show_output_page(&mut self, cmdline: &str, stdout: &str, stderr: &str) {
        self.spawn_output = Some((
            std::cell::Cell::new(std::time::Instant::now()),
            cmdline.to_string(),
            stdout.to_string(),
            stderr.to_string(),
        ));
        let pos = self.new_tab_index(false);
        self.open_tab("ermine://spawn-output", false, pos);
    }

    /// What a spawned process or userscript printed, and `--verbose`'s command line: shown,
    /// not logged (it may hold anything the process was given or found).
    pub fn show_info(&mut self, msg: String) {
        self.info_unlogged("process output", msg);
    }

    pub fn show_error(&mut self, msg: String) {
        self.error_unlogged("process error output", msg);
    }
}
