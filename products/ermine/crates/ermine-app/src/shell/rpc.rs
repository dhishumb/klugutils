//! RPC methods, handled on the main thread (`crate::rpc` owns the socket threads). Every
//! method maps onto the same shell functions the commands use; events are emitted from
//! the places where the state changes (`rpc_emit`) to the connections that subscribed.

use super::*;
use crate::rpc::Responder;
use ermine_core::command::{ArgSpec, CommandSpec};
use ermine_rpc::{
    ERR_CANCELLED, ERR_COMMAND, ERR_INTERNAL, ERR_INVALID_PARAMS, ERR_METHOD_NOT_FOUND,
    ERR_NO_SUCH_TAB, ERR_NOT_READY, PROTOCOL_VERSION, Request, Response, RpcError,
};
use serde_json::{Map, Value as Json, json};

/// How long `js.eval` and `page.*` wait for the page by default (`timeout_ms`).
const PAGE_TIMEOUT_MS: u64 = 15_000;

#[derive(Default)]
pub struct RpcConn {
    subscribed: bool,
    /// Event types wanted; empty = all. `tab.*` matches every `tab.` event.
    types: Vec<String>,
    /// Commands this connection registered (`command.register`); gone with it.
    commands: Vec<String>,
    /// `(mode, key)` bound by this connection (`keys.bind`); unbound with it.
    binds: Vec<(String, String)>,
    /// Ids of the requests we sent to the client, with the invocation they carry.
    next_req: u64,
    pending: HashMap<u64, Invocation>,
}

/// A `command.run` whose command line invoked remote commands: answered once every
/// script replied (or went away), with everything that was said.
pub struct RpcWaiter {
    responder: Responder,
    remaining: Vec<(u64, u64)>,
    messages: Vec<(String, String)>,
}

/// The `remote` tag of a command registered by connection `conn`.
pub(super) fn remote_tag(conn: u64) -> String {
    format!("rpc:{conn}")
}

/// Build a command spec from `command.register` params:
/// `{name, desc?, args?: [{name, kind?, short?, desc?, choices?}], maxsplit?, count?, modes?}`
/// where `kind` is `positional` (default), `optional`, `vararg`, `flag` or `option`.
pub(super) fn spec_from_json(p: &Map<String, Json>, conn: u64) -> Result<CommandSpec, RpcError> {
    let name = str_of(p, "name").ok_or_else(|| invalid("name required"))?;
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    {
        return Err(invalid(&format!(
            "command name {name:?}: use lowercase letters, digits, - and _"
        )));
    }
    let mut spec = CommandSpec::new(&name, &str_of(p, "desc").unwrap_or_default());
    if let Some(args) = p.get("args").and_then(|a| a.as_array()) {
        for a in args {
            let a = a
                .as_object()
                .ok_or_else(|| invalid("args: expected objects"))?;
            let aname = str_of(a, "name").ok_or_else(|| invalid("args: name required"))?;
            let desc = str_of(a, "desc").unwrap_or_default();
            let short = str_of(a, "short").and_then(|s| s.chars().next());
            let mut arg = match str_of(a, "kind").as_deref().unwrap_or("positional") {
                "positional" => ArgSpec::positional(&aname, &desc),
                "optional" => ArgSpec::optional(&aname, &desc),
                "vararg" => ArgSpec::vararg(&aname, &desc, true),
                "flag" => {
                    let mut f = ArgSpec::option(&aname, None, &desc);
                    f.kind = ermine_core::command::ArgKind::Flag {
                        short,
                        takes_value: false,
                        default: None,
                    };
                    f
                }
                "option" => ArgSpec::option(&aname, short, &desc),
                other => return Err(invalid(&format!("args: unknown kind {other}"))),
            };
            if let Some(choices) = a.get("choices").and_then(|c| c.as_array()) {
                arg.choices = Some(
                    choices
                        .iter()
                        .filter_map(|c| c.as_str().map(str::to_string))
                        .collect(),
                );
            }
            spec = spec.arg(arg);
        }
    }
    if let Some(n) = p.get("maxsplit").and_then(|v| v.as_u64()) {
        spec = spec.maxsplit(n as usize);
    }
    if bool_of(p, "count") {
        spec = spec.count();
    }
    if let Some(modes) = p.get("modes").and_then(|m| m.as_array()) {
        let mut list = Vec::new();
        for m in modes {
            let m = m.as_str().unwrap_or("");
            list.push(
                KeyMode::from_name(m)
                    .ok_or_else(|| invalid(&format!("modes: unknown mode {m}")))?,
            );
        }
        spec = spec.modes(&list);
    }
    spec.remote = Some(remote_tag(conn));
    Ok(spec)
}

impl RpcConn {
    fn wants(&self, kind: &str) -> bool {
        self.subscribed
            && (self.types.is_empty()
                || self.types.iter().any(|t| {
                    t == kind
                        || t.strip_suffix('*')
                            .is_some_and(|prefix| kind.starts_with(prefix))
                }))
    }
}

/// Config value -> JSON (dicts become objects).
pub fn to_json(v: &Value) -> Json {
    match v {
        Value::Null => Json::Null,
        Value::Bool(b) => Json::Bool(*b),
        Value::Int(i) => json!(i),
        Value::Float(f) => json!(f),
        Value::Str(s) => Json::String(s.clone()),
        Value::List(l) => Json::Array(l.iter().map(to_json).collect()),
        Value::Dict(d) => Json::Object(d.iter().map(|(k, v)| (k.clone(), to_json(v))).collect()),
    }
}

/// JSON -> config value.
pub fn from_json(v: &Json) -> Value {
    match v {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => match n.as_i64() {
            Some(i) => Value::Int(i),
            None => Value::Float(n.as_f64().unwrap_or(0.0)),
        },
        Json::String(s) => Value::Str(s.clone()),
        Json::Array(l) => Value::List(l.iter().map(from_json).collect()),
        Json::Object(o) => Value::Dict(o.iter().map(|(k, v)| (k.clone(), from_json(v))).collect()),
    }
}

/// A bookmark as RPC returns it: `{url, title, folder, added}` (`folder` `""` is the top
/// level, `added` RFC 3339 or `""`).
fn bookmark_json(b: &ermine_core::urlmarks::Bookmark) -> Json {
    let key = (!b.key.is_empty()).then_some(&b.key);
    json!({"url": b.url, "title": b.title, "folder": b.folder, "added": b.added, "key": key})
}

fn invalid(msg: &str) -> RpcError {
    RpcError::new(ERR_INVALID_PARAMS, msg)
}

fn str_of(p: &Map<String, Json>, key: &str) -> Option<String> {
    p.get(key).and_then(|v| v.as_str()).map(str::to_string)
}

fn bool_of(p: &Map<String, Json>, key: &str) -> bool {
    p.get(key).and_then(|v| v.as_bool()).unwrap_or(false)
}

fn list_of(p: &Map<String, Json>, key: &str) -> Vec<String> {
    p.get(key)
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// `prompt.ask`'s `items` for a text prompt: strings, or `{text, desc?, extra?}` objects
/// (the completion panel's three columns). `None` when absent or empty.
fn suggest_items(p: &Map<String, Json>) -> Option<Vec<ermine_core::completion::Item>> {
    let field = |v: &Json, key: &str| v.get(key).and_then(Json::as_str).unwrap_or("").to_string();
    let items: Vec<_> = p
        .get("items")?
        .as_array()?
        .iter()
        .filter_map(|v| match v {
            Json::String(s) => Some(ermine_core::completion::Item {
                text: s.clone(),
                desc: String::new(),
                extra: String::new(),
            }),
            Json::Object(_) => Some(ermine_core::completion::Item {
                text: field(v, "text"),
                desc: field(v, "desc"),
                extra: field(v, "extra"),
            }),
            _ => None,
        })
        .collect();
    (!items.is_empty()).then_some(items)
}

impl Shell {
    /// RPC state sizes for `ermine://version`: connections, subscribed ones, their
    /// registered commands, bindings and unanswered `command.invoke`s, the waiting
    /// `command.run`s and the invocations sent during the current one.
    pub(super) fn rpc_counts(&self) -> [(&'static str, usize); 7] {
        let sum = |f: fn(&RpcConn) -> usize| self.rpc_conns.values().map(f).sum::<usize>();
        [
            ("rpc connections", self.rpc_conns.len()),
            ("rpc subscribers", sum(|c| c.subscribed as usize)),
            ("rpc commands", sum(|c| c.commands.len())),
            ("rpc bindings", sum(|c| c.binds.len())),
            ("rpc invocations pending", sum(|c| c.pending.len())),
            ("rpc waiters", self.rpc_waiters.len()),
            ("rpc in flight", self.rpc_inflight.len()),
        ]
    }

    pub fn rpc_connected(&mut self, conn: u64) {
        self.rpc_conns.insert(conn, RpcConn::default());
    }

    pub fn rpc_disconnected(&mut self, conn: u64) {
        let Some(c) = self.rpc_conns.remove(&conn) else {
            return;
        };
        for name in &c.commands {
            self.core.registry.unregister(name);
        }
        for (mode, key) in &c.binds {
            self.core.config.bind(mode, key, None, Scope::Temp);
        }
        if !c.commands.is_empty() || !c.binds.is_empty() {
            tracing::info!(
                conn,
                commands = c.commands.len(),
                binds = c.binds.len(),
                "rpc client gone: its commands and bindings removed"
            );
            self.core.apply_config();
        }
        // The on-demand ermine-extras' commands and keys come back as placeholders.
        self.extras_placeholders(false);
        let mut pending: Vec<_> = c.pending.into_iter().collect();
        pending.sort_by_key(|(id, _)| *id);
        for (id, inv) in pending {
            if self.extras_requeue(conn, id, &inv) {
                continue;
            }
            self.rpc_remote_answered(
                conn,
                id,
                vec![(
                    "error".into(),
                    format!("{}: the script that registered it is gone", inv.name),
                )],
            );
        }
    }

    /// Whether a `command.run` waits for `key`.
    pub(super) fn rpc_has_waiter(&self, key: (u64, u64)) -> bool {
        self.rpc_waiters.iter().any(|w| w.remaining.contains(&key))
    }

    /// The invocation a `command.run` waits for is now known as `to`.
    pub(super) fn rpc_rekey(&mut self, from: (u64, u64), to: (u64, u64)) {
        for w in &mut self.rpc_waiters {
            for k in w.remaining.iter_mut().filter(|k| **k == from) {
                *k = to;
            }
        }
    }

    /// A client answered a `command.invoke` of ours: show what it said.
    pub fn rpc_response(&mut self, conn: u64, resp: Response) {
        let id = resp.id.as_u64().unwrap_or(0);
        let name = self
            .rpc_conns
            .get_mut(&conn)
            .and_then(|c| c.pending.remove(&id))
            .map_or_else(|| "remote command".into(), |inv| inv.name);
        let messages: Vec<(String, String)> = match resp.into_result() {
            Ok(v) => ermine_rpc::messages_of(&v)
                .into_iter()
                .map(|m| (m.level, m.text))
                .collect(),
            Err(e) => vec![("error".into(), format!("{name}: {}", e.message))],
        };
        for (level, text) in &messages {
            match level.as_str() {
                "info" => self.info(text.clone()),
                _ => self.error(text.clone()),
            }
        }
        self.rpc_remote_answered(conn, id, messages);
    }

    /// A remote invocation finished: feed the waiting `command.run`, if any. Connection 0
    /// is the shell itself: a search waits for the page's find result (`search.rs`).
    pub(super) fn rpc_remote_answered(
        &mut self,
        conn: u64,
        id: u64,
        messages: Vec<(String, String)>,
    ) {
        let mut done = Vec::new();
        for (i, w) in self.rpc_waiters.iter_mut().enumerate() {
            if w.remaining.contains(&(conn, id)) {
                w.remaining.retain(|r| *r != (conn, id));
                w.messages.extend(messages.iter().cloned());
                if w.remaining.is_empty() {
                    done.push(i);
                }
            }
        }
        for i in done.into_iter().rev() {
            let w = self.rpc_waiters.remove(i);
            let result = json!({"messages": messages_json(&w.messages)});
            match w.messages.iter().find(|(level, _)| level == "error") {
                Some((_, text)) => w
                    .responder
                    .err(RpcError::new(ERR_COMMAND, text.clone()).with_data(result)),
                None => w.responder.ok(result),
            }
        }
    }

    /// Forward an invocation of a remote command to the script that registered it, or to
    /// the on-demand ermine-extras (a placeholder, `ondemand::EXTRAS_TAG`). Returns the
    /// `(conn, request id)` it went out as.
    pub(super) fn rpc_invoke_remote(&mut self, inv: &Invocation, tag: &str) -> Option<(u64, u64)> {
        if tag == ondemand::EXTRAS_TAG {
            self.extras_invoke(inv.clone());
            return None;
        }
        let conn: u64 = tag
            .strip_prefix("rpc:")
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);
        let Some(c) = self.rpc_conns.get_mut(&conn) else {
            self.core.registry.unregister(&inv.name);
            self.extras_placeholders(false);
            self.error(format!(
                "{}: the script that registered it is gone",
                inv.name
            ));
            return None;
        };
        c.next_req += 1;
        let id = c.next_req;
        c.pending.insert(id, inv.clone());
        self.rpc_inflight.push((conn, id));
        let flags: Map<String, Json> = inv
            .args
            .flags
            .iter()
            .map(|(k, v)| {
                let v = match v {
                    ermine_core::command::FlagValue::Set => Json::Bool(true),
                    ermine_core::command::FlagValue::Value(s) => Json::String(s.clone()),
                };
                (k.clone(), v)
            })
            .collect();
        let tab = self.rpc_current_tab();
        let req = Request::new(
            id,
            "command.invoke",
            json!({
                "name": inv.name,
                "args": inv.args.positional,
                "flags": flags,
                "raw_args": inv.raw_args,
                "count": inv.count,
                "tab": tab,
            }),
        );
        if !crate::rpc::send_to(conn, ermine_rpc::line(&req)) {
            // The pending invocation is answered (or queued again) on the way out.
            self.rpc_disconnected(conn);
            return None;
        }
        Some((conn, id))
    }

    /// `startup = [...]` from config.toml, then the bundled `ermine-extras`
    /// (`bundled_extras`), which waits for its first use when the bundle has its manifest
    /// (`extras_setup`): run each with the socket in its environment once the first tab
    /// exists.
    pub(super) fn run_startup_scripts(&mut self) {
        // (program, arguments, what the log and errors call it)
        let mut entries: Vec<(String, Vec<String>, String)> = Vec::new();
        for entry in &self.core.config.startup {
            let mut parts = ermine_core::split::split(entry, false);
            if parts.is_empty() {
                continue;
            }
            let cmd = crate::process::expand_user(&parts.remove(0));
            let args = parts
                .iter()
                .map(|a| crate::process::expand_user(a))
                .collect();
            entries.push((cmd, args, entry.clone()));
        }
        if let Some(extras) = self
            .bundled_extras(&entries)
            .and_then(|p| self.extras_setup(p))
        {
            entries.push((extras, Vec::new(), "ermine-extras (bundled)".into()));
        }
        for (cmd, args, entry) in entries {
            let label = entry.clone();
            tracing::info!(
                "startup: {}",
                crate::process::program_name(entry.split_whitespace().next().unwrap_or_default())
            );
            let started = self.start_script(
                cmd,
                args,
                Box::new(move |s, code| {
                    if let Some(code) = code
                        && code != 0
                    {
                        s.error(format!("startup: {label} exited with status {code}"));
                    }
                }),
            );
            if let Err(e) = started {
                self.error(format!("startup: {entry}: {e}"));
            }
        }
    }

    /// Start an RPC script with the socket and the home directory in its environment; its
    /// stderr lines show as errors.
    pub(super) fn start_script(
        &self,
        cmd: String,
        args: Vec<String>,
        on_exit: crate::process::OnExit,
    ) -> Result<u32, String> {
        let mut env = vec![(
            "ERMINE_DIR".to_string(),
            crate::ermine_dir().display().to_string(),
        )];
        if let Some(s) = crate::rpc::socket() {
            env.push(("ERMINE_RPC_SOCKET".to_string(), s.display().to_string()));
        }
        crate::process::start(crate::process::Spec {
            what: "startup script",
            cmd,
            args,
            env,
            report: crate::process::Report {
                verbose: false,
                output_messages: true,
                output: false,
            },
            on_exit: Some(on_exit),
        })
    }

    /// The `ermine-extras` shipped next to the executable (`cargo xtask bundle` puts it
    /// there), unless `extras.enabled` is off, a `startup` entry runs an `ermine-extras`
    /// already (the user's own build wins, and the commands are not registered twice), or
    /// there is none (a plain `cargo build`).
    fn bundled_extras(&self, startup: &[(String, Vec<String>, String)]) -> Option<String> {
        if !self.core.config.get_bool("extras.enabled") {
            return None;
        }
        let own = startup.iter().any(|(cmd, _, _)| {
            std::path::Path::new(cmd).file_name() == Some(std::ffi::OsStr::new("ermine-extras"))
        });
        if own {
            tracing::debug!("startup runs its own ermine-extras: the bundled one stays off");
            return None;
        }
        let path = std::env::current_exe()
            .ok()?
            .parent()?
            .join("ermine-extras");
        path.is_file().then(|| path.display().to_string())
    }

    pub fn rpc_request(&mut self, conn: u64, req: Request, responder: Option<Responder>) {
        tracing::debug!(
            conn,
            method = req.method,
            pid = std::process::id(),
            "rpc request"
        );
        // Waits for Chromium, or shows a hidden start first (`hidden.rs`).
        let Some((req, mut responder)) = self.rpc_hidden_gate(conn, req, responder) else {
            return;
        };
        let result = self.rpc_dispatch(conn, &req, &mut responder);
        match (responder, result) {
            (Some(r), Ok(v)) => r.ok(v),
            (Some(r), Err(e)) => r.err(e),
            (None, Err(e)) => tracing::warn!("rpc notification {}: {e}", req.method),
            (None, Ok(_)) => {}
        }
    }

    /// Send an event to every subscribed connection.
    pub(super) fn rpc_emit(&mut self, kind: &str, data: Json) {
        if self.rpc_conns.is_empty() {
            return;
        }
        let line = ermine_rpc::line(&Request::notification(
            "event",
            json!({"type": kind, "data": data}),
        ));
        let targets: Vec<u64> = self
            .rpc_conns
            .iter()
            .filter(|(_, c)| c.wants(kind))
            .map(|(id, _)| *id)
            .collect();
        for conn in targets {
            if !crate::rpc::send_to(conn, line.clone()) {
                self.rpc_conns.remove(&conn);
            }
        }
    }

    /// Run `f` collecting the statusbar messages it produces.
    fn rpc_captured(&mut self, f: impl FnOnce(&mut Shell)) -> Vec<(String, String)> {
        self.rpc_capture.push(Vec::new());
        f(self);
        self.rpc_capture.pop().unwrap_or_default()
    }

    pub(super) fn rpc_tab(&self, idx: usize) -> Json {
        match self.tabs.get(idx) {
            Some(tab) => tab_json(tab, idx, idx == self.current, self.win_id),
            None => Json::Null,
        }
    }

    pub(super) fn rpc_current_tab(&self) -> Json {
        self.rpc_tab(self.current)
    }

    fn rpc_tabs(&self) -> Vec<Json> {
        let mut out: Vec<Json> = (0..self.tabs.len()).map(|i| self.rpc_tab(i)).collect();
        for o in self.others_in_order() {
            for (i, tab) in o.tabs.iter().enumerate() {
                out.push(tab_json(tab, i, i == o.current, o.win_id));
            }
        }
        out
    }

    /// Pane `pane` of tab `t` in the active window, as RPC returns it.
    fn rpc_pane(&self, t: usize, pane: usize) -> Json {
        match self.tabs.get(t) {
            Some(tab) if pane < tab.len() => pane_json(tab, pane),
            _ => Json::Null,
        }
    }

    // --- events about tabs and panes --------------------------------------------------------

    /// `(tab id, pane id)` of the pane showing browser `browser` in the active window: what
    /// RPC calls it.
    pub(super) fn rpc_ids_of(&self, browser: i32) -> Option<(u64, u64)> {
        self.locate(browser)
            .map(|(t, p)| (self.tabs[t].id(), self.tabs[t].panes()[p].pane_id))
    }

    pub(super) fn emit_tab_opened(&mut self, idx: usize) {
        if self.quitting || self.rpc_conns.is_empty() {
            return;
        }
        let tab = self.rpc_tab(idx);
        self.rpc_emit("tab.opened", tab);
    }

    pub(super) fn emit_tab_closed(&mut self, tab: u64) {
        if !self.quitting {
            self.rpc_emit("tab.closed", json!({"id": tab}));
        }
    }

    /// A pane (by browser id, or a discarded pane's placeholder id) joined the tab list.
    pub(super) fn emit_pane_opened(&mut self, browser: i32) {
        if let Some((tab, pane)) = self.rpc_ids_of(browser)
            && !self.quitting
        {
            self.rpc_emit("pane.opened", json!({"tab": tab, "pane": pane}));
        }
    }

    pub(super) fn emit_pane_closed(&mut self, tab: u64, pane: u64) {
        if !self.quitting {
            self.rpc_emit("pane.closed", json!({"tab": tab, "pane": pane}));
        }
    }

    /// Tab `t`'s focused pane changed (a click, `pane-focus`, a new or closed pane, ...).
    pub(super) fn emit_pane_focused(&mut self, t: usize) {
        if self.quitting {
            return;
        }
        if let Some(tab) = self.tabs.get(t).filter(|t| !t.is_empty()) {
            let data = json!({"tab": tab.id(), "pane": tab.focused_pane().pane_id});
            self.rpc_emit("pane.focused", data);
        }
    }

    // --- naming tabs and panes in requests ----------------------------------------------------

    /// Tab `id` (a tab's own id, never a pane id) in the active window. No window changes.
    fn tab_in_window(&self, id: i64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id() as i64 == id)
    }

    /// Tab `id` in any window, which becomes the active one.
    fn rpc_tab_by_id(&mut self, id: i64) -> Result<usize, RpcError> {
        if let Some(i) = self.tab_in_window(id) {
            return Ok(i);
        }
        let other = self.others.iter().find_map(|o| {
            o.tabs
                .iter()
                .find(|t| t.id() as i64 == id)
                .map(|t| t.focused_pane().id)
        });
        if let Some(browser) = other {
            self.activate_browser_window(browser);
        }
        self.tab_in_window(id)
            .ok_or_else(|| RpcError::new(ERR_NO_SUCH_TAB, format!("no tab with id {id}")))
    }

    /// The tab a request names with `key` (`id` for `tab.*`, `tab` for `pane.*`; any
    /// window, which becomes active) or `index` (1-based in the active window, negative
    /// from the end); else the current tab.
    fn rpc_tab_param(&mut self, p: &Map<String, Json>, key: &str) -> Result<usize, RpcError> {
        if let Some(v) = p.get(key).filter(|v| !v.is_null()) {
            let id = v
                .as_i64()
                .ok_or_else(|| invalid(&format!("{key}: expected a tab id")))?;
            return self.rpc_tab_by_id(id);
        }
        if let Some(index) = p.get("index").and_then(|v| v.as_i64()) {
            let len = self.tabs.len() as i64;
            let i = if index < 0 { len + index + 1 } else { index };
            if (1..=len).contains(&i) {
                return Ok((i - 1) as usize);
            }
            return Err(RpcError::new(
                ERR_NO_SUCH_TAB,
                format!("There's no tab with index {index}!"),
            ));
        }
        if self.tabs.is_empty() {
            return Err(RpcError::new(ERR_NO_SUCH_TAB, "no tab"));
        }
        Ok(self.current)
    }

    /// The tab named `name` in the active window, else in another, which becomes active.
    fn rpc_tab_by_name(&mut self, name: &str) -> Result<Option<usize>, RpcError> {
        let invalid = |e: String| RpcError::new(ERR_INVALID_PARAMS, e);
        if let Some(t) = self.tab_by_name(name).map_err(invalid)? {
            return Ok(Some(t));
        }
        let browser = self.others.iter().find_map(|o| {
            let names: Vec<Option<&str>> = o.tabs.iter().map(|t| t.name()).collect();
            match ermine_core::panes::match_name(&names, name) {
                ermine_core::panes::NameMatch::One(t) => Some(o.tabs[t].focused_pane().id),
                _ => None,
            }
        });
        let Some(browser) = browser else {
            return Ok(None);
        };
        self.activate_browser_window(browser);
        Ok(self.locate(browser).map(|(t, _)| t))
    }

    /// The tab of a `tab.*` request: `id`, `index` or the current tab.
    fn rpc_tab_index(&mut self, p: &Map<String, Json>) -> Result<usize, RpcError> {
        self.rpc_tab_param(p, "id")
    }

    /// `(tab, pane)` of the pane a request names with `pane` (a pane id, any window;
    /// that window becomes active).
    fn rpc_pane_param(&mut self, p: &Map<String, Json>) -> Result<(usize, usize), RpcError> {
        let id = p
            .get("pane")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| invalid("pane required (a pane id)"))?;
        if self.locate_pane(id).is_none()
            && let Some(browser) = self
                .others
                .iter()
                .flat_map(|o| o.tabs.iter().flat_map(|t| t.panes()))
                .find(|p| p.pane_id == id)
                .map(|p| p.id)
        {
            self.activate_browser_window(browser);
        }
        self.locate_pane(id)
            .ok_or_else(|| RpcError::new(ERR_NO_SUCH_TAB, format!("no pane with id {id}")))
    }

    /// The browser a page method acts on: `pane` if given, else the focused pane of the
    /// tab the request names. A discarded pane has none, and is not loaded for this.
    fn rpc_page_target(&mut self, p: &Map<String, Json>) -> Result<i32, RpcError> {
        let (t, pane) = if p.get("pane").is_some_and(|v| !v.is_null()) {
            self.rpc_pane_param(p)?
        } else {
            let t = self.rpc_tab_index(p)?;
            (t, self.tabs[t].focused())
        };
        let pane = &self.tabs[t].panes()[pane];
        if pane.browser.is_none() {
            return Err(RpcError::new(
                ERR_INVALID_PARAMS,
                format!(
                    "pane {} is discarded; focus it (pane.focus) to load it again",
                    pane.pane_id
                ),
            ));
        }
        Ok(pane.id)
    }

    fn rpc_windows(&self) -> Vec<Json> {
        // Privacy belongs to tabs since 2.2: `private_tabs` counts them (a session keeps
        // the others; `install.sh` reads it), and a window is `private` when all its
        // tabs are.
        let window = |id: u32, active: bool, tabs: &[Tab], current: usize| {
            let private = tabs.iter().filter(|t| tab_private(t)).count();
            json!({
                "id": id, "active": active,
                "private": private > 0 && private == tabs.len(),
                "private_tabs": private,
                "tabs": tabs.len(), "current": current + 1,
            })
        };
        let mut out = vec![window(self.win_id, true, &self.tabs, self.current)];
        for o in self.others_in_order() {
            out.push(window(o.win_id, false, &o.tabs, o.current));
        }
        out
    }

    fn rpc_raise_window(&mut self) {
        // A test's invisible windows stay unshown (`ERMINE_TEST_INVISIBLE`).
        if crate::test_invisible() {
            return;
        }
        if let Some(w) = self.window.clone() {
            w.focus_window();
            // X11: an explicit request to show Ermine (`ermine URL`) is a new appearance:
            // a fullscreen window over it is asked once to leave fullscreen (dwm only
            // marks the raised window urgent).
            #[cfg(target_os = "linux")]
            {
                self.note_appeared(&w);
                self.handle_covered(&w);
            }
        }
    }

    /// `ermine URL...` from another process (or qutebrowser's IPC): open per
    /// `new_instance_open_target`, then run the `:commands`.
    pub(super) fn rpc_instance_open(&mut self, p: &Map<String, Json>) -> Result<Json, RpcError> {
        let mut urls = list_of(p, "urls");
        let commands = list_of(p, "commands");
        let cwd = str_of(p, "cwd");
        let target = str_of(p, "target")
            .unwrap_or_else(|| self.core.config.get_string("new_instance_open_target"));
        if urls.is_empty() && commands.is_empty() {
            urls.push(self.start_page());
        }
        if !target.ends_with("silent") {
            self.rpc_raise_window();
        }
        let messages = self.rpc_captured(|s| {
            for raw in &urls {
                // A relative file path is relative to the caller's directory.
                let url = match &cwd {
                    Some(cwd) if !raw.contains("://") && !raw.starts_with("file:") => {
                        let path = std::path::Path::new(cwd).join(raw);
                        if path.exists() {
                            format!("file://{}", path.display())
                        } else {
                            s.fuzzy_url(raw)
                        }
                    }
                    _ => s.fuzzy_url(raw),
                };
                match target.as_str() {
                    "window" => s.open_window(vec![url], 0, false),
                    // A window whose tab is private (a private tab under `window.single`).
                    "private-window" => s.open_window(vec![url], 0, true),
                    "tab-bg" | "tab-bg-silent" | "tab-silent" => {
                        let pos = s.new_tab_index(false);
                        s.open_tab_in(&url, true, pos, None);
                    }
                    _ => {
                        // From outside: a normal tab, whatever the current tab is.
                        let pos = s.new_tab_index(false);
                        s.open_tab_in(&url, false, pos, None);
                    }
                }
            }
            for c in &commands {
                s.run_command_line(c.trim_start_matches(':'), None);
            }
        });
        Ok(json!({"messages": messages_json(&messages)}))
    }

    fn rpc_dispatch(
        &mut self,
        conn: u64,
        req: &Request,
        responder: &mut Option<Responder>,
    ) -> Result<Json, RpcError> {
        let p = req.params();
        match req.method.as_str() {
            "version" => {
                let mut v = json!({
                    "ermine": crate::VERSION,
                    "chromium": crate::chromium_version(),
                    "cef": String::from_utf8_lossy(cef::sys::CEF_VERSION).trim_end_matches('\0'),
                    "protocol": PROTOCOL_VERSION,
                    "socket": crate::rpc::socket().map(|p| p.display().to_string()),
                    // Since 2.2: what this build can do, for clients that would otherwise
                    // compare versions.
                    "features": FEATURES,
                    // Since 3.10: started with `--hidden` and not shown yet.
                    "hidden": self.is_hidden(),
                });
                // Since 1.5: the Chromium update check's last result, once there is one.
                if let Some(c) = self.chromium_check_json() {
                    v["chromium_stable"] = c;
                }
                // Since 2.0: whether the encrypted store opened (`install.sh` checks it
                // after an upgrade and puts the old build back when it did not).
                let (state, error) = crate::store::state_now();
                v["store"] = json!({"state": state, "error": error});
                Ok(v)
            }
            "command.run" => {
                let command = str_of(&p, "command").ok_or_else(|| invalid("command required"))?;
                let count = p.get("count").and_then(|v| v.as_u64()).map(|c| c as usize);
                if !self.cef_ready || self.tabs.is_empty() {
                    return Err(RpcError::new(
                        ERR_NOT_READY,
                        "the browser is still starting",
                    ));
                }
                self.rpc_inflight.clear();
                let messages = self.rpc_captured(|s| s.run_command_line(&command, count));
                let inflight = std::mem::take(&mut self.rpc_inflight);
                // Remote commands answer later: hold the reply until every script did.
                if !inflight.is_empty()
                    && let Some(r) = responder.take()
                {
                    self.rpc_waiters.push(RpcWaiter {
                        responder: r,
                        remaining: inflight,
                        messages,
                    });
                    return Ok(Json::Null);
                }
                let result = json!({"messages": messages_json(&messages)});
                match messages.iter().find(|(level, _)| level == "error") {
                    Some((_, text)) => {
                        Err(RpcError::new(ERR_COMMAND, text.clone()).with_data(result))
                    }
                    None => Ok(result),
                }
            }
            "instance.open" => {
                if !self.cef_ready {
                    return Err(RpcError::new(
                        ERR_NOT_READY,
                        "the browser is still starting",
                    ));
                }
                self.rpc_instance_open(&p)
            }
            "config.get" => {
                let name = str_of(&p, "name").ok_or_else(|| invalid("name required"))?;
                if ermine_core::config::spec(&name).is_none() {
                    return Err(invalid(
                        &ermine_core::config::no_such_setting(&name).to_string(),
                    ));
                }
                let value = match str_of(&p, "url") {
                    Some(url) => self.core.config.get_for(&name, Some(&url)),
                    None => self.core.config.get(&name),
                };
                Ok(json!({"name": name, "value": to_json(&value)}))
            }
            "config.set" => {
                let name = str_of(&p, "name").ok_or_else(|| invalid("name required"))?;
                let value = p.get("value").ok_or_else(|| invalid("value required"))?;
                let temp = bool_of(&p, "temp");
                let pattern = self
                    .parse_pattern(str_of(&p, "pattern").as_deref())
                    .map_err(|e| invalid(&e))?;
                let scope = if temp { Scope::Temp } else { Scope::Auto };
                let stored = match value {
                    Json::String(s) => self
                        .core
                        .config
                        .set_str(&name, s, pattern.as_ref(), scope)
                        .map_err(|e| invalid(&e.to_string()))?,
                    other => {
                        let v = from_json(other);
                        self.core
                            .config
                            .set(&name, v.clone(), pattern.as_ref(), scope)
                            .map_err(|e| invalid(&e.to_string()))?;
                        v
                    }
                };
                self.after_config_change(temp);
                Ok(json!({"name": name, "value": to_json(&stored)}))
            }
            "config.unset" => {
                let name = str_of(&p, "name").ok_or_else(|| invalid("name required"))?;
                let temp = bool_of(&p, "temp");
                let pattern = self
                    .parse_pattern(str_of(&p, "pattern").as_deref())
                    .map_err(|e| invalid(&e))?;
                let scope = if temp { Scope::Temp } else { Scope::Auto };
                let removed = self.core.config.unset(&name, pattern.as_ref(), scope);
                self.after_config_change(temp);
                Ok(
                    json!({"name": name, "removed": removed, "value": to_json(&self.core.config.get(&name))}),
                )
            }
            "tab.list" => Ok(Json::Array(self.rpc_tabs())),
            "tab.current" => Ok(self.rpc_current_tab()),
            "tab.open" => {
                if !self.cef_ready {
                    return Err(RpcError::new(
                        ERR_NOT_READY,
                        "the browser is still starting",
                    ));
                }
                let private = bool_of(&p, "private");
                // Since 2.2 a private tab needs no URL (the default page, as `:open -p`).
                let url = match str_of(&p, "url") {
                    Some(url) => self.fuzzy_url(&url),
                    None if private => self.default_page(),
                    None => return Err(invalid("url required")),
                };
                let background = bool_of(&p, "background");
                let related = bool_of(&p, "related");
                if str_of(&p, "window").as_deref() == Some("new") {
                    self.open_window(vec![url], 0, private);
                    return Ok(Json::Null);
                }
                let private = match private {
                    true => Some(self.new_private().ok_or_else(|| {
                        RpcError::new(ERR_INTERNAL, "could not create a private context")
                    })?),
                    false => None,
                };
                let pos = self.new_tab_index(related);
                if self.open_tab_in(&url, background, pos, private) {
                    Ok(self.rpc_tab(pos))
                } else {
                    Err(RpcError::new(ERR_INTERNAL, "could not open the tab"))
                }
            }
            "tab.close" => {
                let idx = self.rpc_tab_index(&p)?;
                let closed = self.close_tab(idx, bool_of(&p, "force"));
                Ok(json!({"closed": closed}))
            }
            "tab.focus" => {
                // `name` (since 3.13): the tab with that name (`tab-rename`), exact, any
                // case, the start or a part of one; several equally good is an error.
                let idx = match str_of(&p, "name") {
                    Some(name) => match self.rpc_tab_by_name(&name)? {
                        Some(t) => t,
                        None => {
                            return Err(RpcError::new(
                                ERR_NO_SUCH_TAB,
                                format!("no tab named '{name}'"),
                            ));
                        }
                    },
                    None => self.rpc_tab_index(&p)?,
                };
                self.switch_to(idx);
                self.rpc_raise_window();
                Ok(self.rpc_tab(idx))
            }
            "js.eval" | "page.text" | "page.html" | "page.selection" => {
                let id = self.rpc_page_target(&p)?;
                let code = match req.method.as_str() {
                    "js.eval" => str_of(&p, "code").ok_or_else(|| invalid("code required"))?,
                    "page.text" => "document.body ? document.body.innerText : ''".to_string(),
                    "page.html" => {
                        "document.documentElement ? document.documentElement.outerHTML : ''"
                            .to_string()
                    }
                    _ => "window.getSelection ? String(window.getSelection()) : ''".to_string(),
                };
                // Answered by the page or, after `timeout_ms` (default 15 s), by the
                // timer with an error that says so: a stalled engine never leaves a client
                // waiting for ever (since 3.13).
                let wait = Duration::from_millis(
                    p.get("timeout_ms")
                        .and_then(Json::as_u64)
                        .unwrap_or(PAGE_TIMEOUT_MS)
                        .clamp(100, 600_000),
                );
                let r = Rc::new(RefCell::new(responder.take()));
                let timer = r.clone();
                self.call_after(wait, move |s| {
                    if let Some(r) = timer.borrow_mut().take() {
                        let why = s.watch_why_unanswered();
                        tracing::warn!("rpc: page call unanswered after {wait:?}");
                        r.err(
                            RpcError::new(
                                ERR_INTERNAL,
                                format!(
                                    "no answer from the page in {} ms ({why})",
                                    wait.as_millis()
                                ),
                            )
                            .with_data(json!({"timeout": true})),
                        );
                    }
                });
                let answer = move |_: &mut Shell, result: Result<Json, String>| {
                    if let Some(r) = r.borrow_mut().take() {
                        match result {
                            Ok(v) => r.ok(v),
                            Err(e) => r.err(RpcError::new(ERR_INTERNAL, e)),
                        }
                    }
                };
                // `js.eval` runs in the page's world (a script reads the page's globals);
                // the reads of `page.*` in Ermine's, where the page cannot change them.
                if req.method == "js.eval" {
                    self.eval_page_result_in(id, &code, answer);
                } else {
                    self.eval_js_result_in(id, &code, answer);
                }
                Ok(Json::Null)
            }
            "pane.list" => {
                let t = self.rpc_tab_param(&p, "tab")?;
                Ok(Json::Array(
                    (0..self.tabs[t].len())
                        .map(|i| self.rpc_pane(t, i))
                        .collect(),
                ))
            }
            "pane.open" => {
                if !self.cef_ready {
                    return Err(RpcError::new(
                        ERR_NOT_READY,
                        "the browser is still starting",
                    ));
                }
                let t = self.rpc_tab_param(&p, "tab")?;
                let url = match str_of(&p, "url") {
                    Some(u) => self.fuzzy_url(&u),
                    None => self.default_page(),
                };
                let at = match str_of(&p, "position") {
                    Some(pos) => NewPosition::parse(&pos).ok_or_else(|| {
                        invalid(&format!("position: expected stack or master, got {pos}"))
                    })?,
                    None => NewPosition::parse(&self.core.config.get_string("panes.new_position"))
                        .unwrap_or_default(),
                };
                let id = self
                    .add_pane_to(t, &url, at)
                    .ok_or_else(|| RpcError::new(ERR_INTERNAL, "could not open the pane"))?;
                let (t, i) = self
                    .locate(id)
                    .ok_or_else(|| RpcError::new(ERR_INTERNAL, "the new pane went away"))?;
                Ok(self.rpc_pane(t, i))
            }
            "pane.close" => {
                let (t, i) = self.rpc_pane_param(&p)?;
                let closed = self.close_pane_at(t, i, bool_of(&p, "force"));
                Ok(json!({"closed": closed}))
            }
            "pane.focus" => {
                let (t, i) = self.rpc_pane_param(&p)?;
                let id = self.tabs[t].panes()[i].pane_id;
                self.select_pane(t, i);
                self.rpc_raise_window();
                let (t, i) = self.locate_pane(id).unwrap_or((t, i));
                Ok(self.rpc_pane(t, i))
            }
            "pane.move" => {
                let (t, i) = self.rpc_pane_param(&p)?;
                // Views cannot change their parent window: the target is in this window.
                let to = match (p.get("tab"), p.get("index").and_then(|v| v.as_i64())) {
                    (Some(Json::String(s)), _) if s == "new" => None,
                    (Some(v), _) if v.is_i64() => {
                        let id = v.as_i64().unwrap_or(0);
                        Some(self.tab_in_window(id).ok_or_else(|| {
                            RpcError::new(
                                ERR_NO_SUCH_TAB,
                                format!("no tab with id {id} in the pane's window"),
                            )
                        })?)
                    }
                    (None, Some(index)) => {
                        let len = self.tabs.len() as i64;
                        let k = if index < 0 { len + index + 1 } else { index };
                        if !(1..=len).contains(&k) {
                            return Err(RpcError::new(
                                ERR_NO_SUCH_TAB,
                                format!("There's no tab with index {index}!"),
                            ));
                        }
                        Some((k - 1) as usize)
                    }
                    _ => return Err(invalid("tab required: a tab id or \"new\" (or index)")),
                };
                match to {
                    None if self.tabs[t].len() < 2 => {
                        return Err(invalid("The tab has only one pane"));
                    }
                    Some(to) if to == t => {
                        return Err(invalid("The pane is already in that tab"));
                    }
                    _ => {}
                }
                self.select_pane(t, i);
                let moved = match to {
                    None => self.break_pane(),
                    Some(to) => self.move_pane(to),
                };
                let idx = moved.map_err(|e| invalid(&e))?;
                Ok(self.rpc_tab(idx))
            }
            "pane.layout" => {
                let t = self.rpc_tab_param(&p, "tab")?;
                let layout = str_of(&p, "layout").ok_or_else(|| invalid("layout required"))?;
                match layout.as_str() {
                    "toggle" => self.tabs[t].toggle_zoom(),
                    name => match Layout::parse(name) {
                        Some(l) => self.tabs[t].set_layout(l),
                        None => {
                            return Err(invalid(&format!(
                                "layout: expected tile, monocle or toggle, got {name}"
                            )));
                        }
                    },
                }
                if t == self.current {
                    self.panes_changed();
                }
                Ok(self.rpc_tab(t))
            }
            "message.show" => {
                let text = str_of(&p, "text").ok_or_else(|| invalid("text required"))?;
                match str_of(&p, "level").as_deref() {
                    Some("error") | Some("warning") => self.error(text),
                    _ => self.info(text),
                }
                Ok(Json::Null)
            }
            "prompt.ask" => {
                let title = str_of(&p, "title").ok_or_else(|| invalid("title required"))?;
                let kind = str_of(&p, "kind").unwrap_or_else(|| "text".into());
                let r = responder.take();
                let kind = match kind.as_str() {
                    "yesno" => PromptKind::YesNo {
                        default_yes: bool_of(&p, "default"),
                        on_answer: Box::new(move |_, yes| {
                            if let Some(r) = r {
                                r.ok(json!({"answer": yes}))
                            }
                        }),
                    },
                    "alert" => PromptKind::Alert {
                        on_close: Box::new(move |_| {
                            if let Some(r) = r {
                                r.ok(json!({"answer": null}))
                            }
                        }),
                    },
                    "text" => {
                        // `items`: suggestions filtered as the answer is typed (as `gM`'s
                        // folders are); the result then names the item the answer is.
                        let items = suggest_items(&p);
                        let texts: Option<Vec<String>> = items
                            .as_ref()
                            .map(|v| v.iter().map(|i| i.text.clone()).collect());
                        PromptKind::Text {
                            default: str_of(&p, "default").unwrap_or_default(),
                            suggest: items.map(|v| ("Items".to_string(), v)),
                            on_answer: Box::new(move |_, answer| {
                                if let Some(r) = r {
                                    match (answer, texts) {
                                        (Some(text), Some(texts)) => {
                                            let index = texts.iter().position(|t| *t == text);
                                            r.ok(json!({"answer": text, "index": index}))
                                        }
                                        (Some(text), None) => r.ok(json!({"answer": text})),
                                        (None, _) => {
                                            r.err(RpcError::new(ERR_CANCELLED, "prompt dismissed"))
                                        }
                                    }
                                }
                            }),
                        }
                    }
                    "choice" => {
                        let items = list_of(&p, "items");
                        if items.is_empty() {
                            return Err(invalid("choice: items required"));
                        }
                        let selected = p
                            .get("default")
                            .and_then(|v| v.as_u64())
                            .map(|i| (i as usize).min(items.len() - 1))
                            .unwrap_or(0);
                        let names = items.clone();
                        PromptKind::Choice {
                            items,
                            selected,
                            on_answer: Box::new(move |_, answer| {
                                if let Some(r) = r {
                                    match answer {
                                        Some(i) => r.ok(json!({"answer": i, "item": names.get(i)})),
                                        None => {
                                            r.err(RpcError::new(ERR_CANCELLED, "prompt dismissed"))
                                        }
                                    }
                                }
                            }),
                        }
                    }
                    other => return Err(invalid(&format!("unknown prompt kind {other}"))),
                };
                self.ask(Prompt { title, kind });
                Ok(Json::Null)
            }
            "command.register" => {
                let spec = spec_from_json(&p, conn)?;
                let name = spec.name.clone();
                if let Some(existing) = self.core.registry.get(&name) {
                    if existing.remote.is_none() {
                        return Err(invalid(&format!("{name} is a built-in command")));
                    }
                    // An on-demand ermine-extras placeholder gives way to any script.
                    let mine = existing.remote.as_deref() == Some(&remote_tag(conn))
                        || existing.remote.as_deref() == Some(ondemand::EXTRAS_TAG);
                    if !mine {
                        return Err(invalid(&format!("{name} is registered by another script")));
                    }
                }
                self.core.registry.register(spec);
                let c = self.rpc_conns.entry(conn).or_default();
                if !c.commands.contains(&name) {
                    c.commands.push(name.clone());
                }
                self.extras_registered(conn, &name);
                Ok(json!({"name": name}))
            }
            "command.unregister" => {
                let name = str_of(&p, "name").ok_or_else(|| invalid("name required"))?;
                let mine = self
                    .rpc_conns
                    .get(&conn)
                    .is_some_and(|c| c.commands.contains(&name));
                if !mine {
                    return Err(invalid(&format!(
                        "{name} is not registered by this connection"
                    )));
                }
                self.core.registry.unregister(&name);
                if let Some(c) = self.rpc_conns.get_mut(&conn) {
                    c.commands.retain(|n| n != &name);
                }
                self.extras_placeholders(false);
                Ok(json!({"name": name}))
            }
            "keys.bind" => {
                let key = str_of(&p, "key").ok_or_else(|| invalid("key required"))?;
                let command = str_of(&p, "command").ok_or_else(|| invalid("command required"))?;
                let mode = str_of(&p, "mode").unwrap_or_else(|| "normal".into());
                let seq = KeySequence::parse(&key)
                    .map_err(|e| invalid(&format!("invalid key {key}: {e}")))?;
                KeyMode::from_name(&mode)
                    .ok_or_else(|| invalid(&format!("unknown mode {mode}")))?;
                // A script's default binding gives way to whatever binds the key already
                // (a default, config.toml, `:bind`, another script).
                if bool_of(&p, "if_unbound")
                    && let Some((_, bound)) = self
                        .core
                        .modeman
                        .config()
                        .bindings_for(&mode)
                        .find(|(k, _)| **k == seq)
                {
                    return Ok(
                        json!({"key": key, "mode": mode, "command": bound.to_string(), "bound": false}),
                    );
                }
                let first = command.split_whitespace().next().unwrap_or("");
                if self.core.registry.get(first).is_none()
                    && !self.core.parser_config.aliases.contains_key(first)
                {
                    return Err(invalid(&format!("no such command: {first}")));
                }
                // Session-only (`Scope::Temp`): never written to autoconfig.toml.
                self.core
                    .config
                    .bind(&mode, &key, Some(&command), Scope::Temp);
                self.core.apply_config();
                let c = self.rpc_conns.entry(conn).or_default();
                if !c.binds.contains(&(mode.clone(), key.clone())) {
                    c.binds.push((mode.clone(), key.clone()));
                }
                Ok(json!({"key": key, "mode": mode, "command": command, "bound": true}))
            }
            "keys.unbind" => {
                let key = str_of(&p, "key").ok_or_else(|| invalid("key required"))?;
                let mode = str_of(&p, "mode").unwrap_or_else(|| "normal".into());
                self.core.config.bind(&mode, &key, None, Scope::Temp);
                self.core.apply_config();
                if let Some(c) = self.rpc_conns.get_mut(&conn) {
                    c.binds.retain(|b| b != &(mode.clone(), key.clone()));
                }
                Ok(json!({"key": key, "mode": mode}))
            }
            "events.subscribe" => {
                let types = list_of(&p, "types");
                let c = self.rpc_conns.entry(conn).or_default();
                c.subscribed = true;
                c.types = types;
                Ok(Json::Null)
            }
            "events.unsubscribe" => {
                if let Some(c) = self.rpc_conns.get_mut(&conn) {
                    c.subscribed = false;
                    c.types.clear();
                }
                Ok(Json::Null)
            }
            "bookmark.list" => {
                let folder = str_of(&p, "folder")
                    .map(|f| ermine_core::urlmarks::normalize_folder(&f))
                    .unwrap_or_default();
                let below = format!("{folder}/");
                Ok(Json::Array(
                    self.urlmarks
                        .bookmarks
                        .iter()
                        .filter(|b| {
                            folder.is_empty() || b.folder == folder || b.folder.starts_with(&below)
                        })
                        .map(bookmark_json)
                        .collect(),
                ))
            }
            "bookmark.add" => {
                let (url, title) = match str_of(&p, "url") {
                    Some(u) => (self.fuzzy_url(&u), str_of(&p, "title").unwrap_or_default()),
                    None => (
                        hints::strip_password(&self.state.url),
                        str_of(&p, "title").unwrap_or_else(|| self.state.title.clone()),
                    ),
                };
                if url.is_empty() {
                    return Err(invalid("url required (no current page)"));
                }
                let folder = str_of(&p, "folder").unwrap_or_default();
                let toggle = bool_of(&p, "toggle");
                let messages = self.rpc_captured(|s| s.bookmark_add(&url, &title, &folder, toggle));
                let result = json!({"messages": messages_json(&messages)});
                if let Some((_, text)) = messages.iter().find(|(level, _)| level == "error") {
                    return Err(RpcError::new(ERR_COMMAND, text.clone()).with_data(result));
                }
                // `null` when `toggle` removed it.
                Ok(self
                    .urlmarks
                    .bookmarks
                    .get(&url)
                    .map_or(Json::Null, bookmark_json))
            }
            "window.list" => Ok(Json::Array(self.rpc_windows())),
            "window.raise" => {
                self.rpc_raise_window();
                Ok(Json::Null)
            }
            // Since 3.9 (feature `search-results`): a results page read out of sight.
            "search.results" => self.rpc_search_results(&p, responder),
            "search.summary" => self.rpc_search_summary(&p, responder),
            "quit" => {
                self.quit();
                Ok(Json::Null)
            }
            other => Err(RpcError::new(
                ERR_METHOD_NOT_FOUND,
                format!("unknown method {other}"),
            )),
        }
    }
}

/// A tab as RPC returns it: where it is, what its focused pane shows (`url`, `title`,
/// `loading`, so single-pane scripts read a tab as a page) and its panes.
/// `version`'s `features`: names a client checks instead of comparing versions. A name
/// stays once it is listed (`docs/RPC.md`).
const FEATURES: &[&str] = &[
    "private-tabs",
    "single-window",
    "search-results",
    "hidden-start",
    "search-answers",
];

fn tab_json(tab: &Tab, idx: usize, current: bool, window: u32) -> Json {
    let p = tab.focused_pane();
    json!({
        "index": idx + 1,
        "id": tab.id(),
        "window": window,
        "url": p.url,
        "title": p.title,
        "loading": p.loading,
        "pinned": tab.pinned(),
        "current": current,
        "private": tab_private(tab),
        "name": tab.name(),
        "layout": tab.layout().name(),
        "discarded": p.browser.is_none(),
        "pane_count": tab.len(),
        "panes": (0..tab.len()).map(|i| pane_json(tab, i)).collect::<Vec<_>>(),
    })
}

/// Pane `i` of `tab`: `{id, tab, url, title, loading, focused, name, discarded}`; `id` is
/// the pane id (stable across a discard, unlike its browser's), `tab` its tab's id.
fn pane_json(tab: &Tab, i: usize) -> Json {
    let p = &tab.panes()[i];
    json!({
        "id": p.pane_id,
        "tab": tab.id(),
        "url": p.url,
        "title": p.title,
        "loading": p.loading,
        "focused": i == tab.focused(),
        "name": p.name,
        "discarded": p.browser.is_none(),
    })
}

fn messages_json(messages: &[(String, String)]) -> Json {
    Json::Array(
        messages
            .iter()
            .map(|(level, text)| json!({"level": level, "text": text}))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_names_the_hidden_start() {
        assert!(FEATURES.contains(&ermine_core::hidden::FEATURE));
        // Names stay once listed.
        for f in ["private-tabs", "single-window", "search-results"] {
            assert!(FEATURES.contains(&f), "{f}");
        }
    }

    #[test]
    fn subscriptions() {
        let mut c = RpcConn::default();
        assert!(!c.wants("tab.url"));
        c.subscribed = true;
        assert!(c.wants("tab.url"));
        c.types = vec!["tab.*".into(), "quit".into()];
        assert!(c.wants("tab.url"));
        assert!(c.wants("quit"));
        assert!(!c.wants("mode.entered"));
    }

    #[test]
    fn prompt_items() {
        let p = json!({"items": ["a", {"text": "t2", "desc": "Title", "extra": "https://x"}, 3]});
        let items = suggest_items(p.as_object().unwrap()).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!((items[0].text.as_str(), items[0].desc.as_str()), ("a", ""));
        assert_eq!(
            (
                items[1].text.as_str(),
                items[1].desc.as_str(),
                items[1].extra.as_str()
            ),
            ("t2", "Title", "https://x")
        );
        assert!(suggest_items(json!({"items": []}).as_object().unwrap()).is_none());
        assert!(suggest_items(json!({}).as_object().unwrap()).is_none());
    }

    #[test]
    fn json_round_trip() {
        let v = Value::Dict(vec![
            (
                "a".into(),
                Value::List(vec![Value::Int(1), Value::Str("x".into())]),
            ),
            ("b".into(), Value::Bool(true)),
            ("c".into(), Value::Null),
        ]);
        let j = to_json(&v);
        assert_eq!(j, json!({"a": [1, "x"], "b": true, "c": null}));
        assert_eq!(from_json(&j), v);
    }
}
