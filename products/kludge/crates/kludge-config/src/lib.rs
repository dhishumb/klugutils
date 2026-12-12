//! User config for kludge. Parsed from the `config` document (the
//! config store in the database; see `kludge_storage::ConfigStore`) once
//! at startup, then handed around as `Arc<Config>` to every consumer:
//! the app shell, the chat / agent layer, and the tab crates that
//! need sub-config sections (`EditorConfig`, `GitConfig`, …).
//!
//! Phase 1.7 lifted this module verbatim from `kludge-core/src/config.rs`.
//! Living in its own crate (instead of inside the binary) lets the
//! per-tab crates depend on `kludge-config` directly and keeps the
//! dependency graph acyclic.

use std::{collections::BTreeMap, fs, path::PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Active profile + profile directory. When `profile.active` is non-empty
    /// (or `$KLUDGE_PROFILE` is set) the named file under `profile.dir` is
    /// deep-merged on top of the base config at load time.
    pub profile: ProfileConfig,
    /// Network knobs (proxy, ca_bundle, extra_headers, timeout) for the
    /// CLI's HTTP calls (`fetch-models`, `models`, `slm`);
    /// `[router.embeddings.network]` overrides them. Agents read neither
    /// (`AgentConfig` has no `network`).
    pub network: NetworkConfig,
    /// `[policy.roles.<role>]` bindings. Accepted, read by nothing yet
    /// (`DEFAULT_TOML` says so).
    pub policy: PolicyConfig,
    pub chat: ChatConfig,
    pub router: RouterConfig,
    pub agents: Vec<AgentConfig>,
    pub routes: BTreeMap<String, Vec<String>>,
    pub coder: CoderConfig,
    pub git: GitConfig,
    pub editor: EditorConfig,
    pub explorer: ExplorerConfig,
    /// `[files]` - the Files tab's behaviour (trash, sort).
    pub files: FilesConfig,
    pub search: SearchConfig,
    pub ui: UiConfig,
    pub lsp: LspConfig,
    /// `[http]` - the HTTP tab.
    pub http: HttpConfig,
    /// `[cloud]` - the Cloud tab (Valkey / S3 / DynamoDB).
    pub cloud: CloudConfig,
    /// `[notes]` - the Notes tab (vault folder, trash, templates).
    pub notes: NotesConfig,
    /// Profiles (the `env/profiles` store): which one a new session
    /// starts on. `[env]` is the deprecated spelling (accepted with a
    /// load warning, see `migrate_env_table`).
    #[serde(alias = "env")]
    pub profiles: ProfilesConfig,
}

/// Name of the profile a session starts on when `[profiles] active` is empty.
pub const DEFAULT_PROFILE: &str = "local";

/// `[profiles]` - the `KEY=value` sets (an `http` part for `{{KEY}}` in
/// the HTTP tab, an `env` part for the environment of what a session
/// spawns). The active profile is per session; this is only the
/// starting one. Not to be confused with `[profile]`, the config
/// overlay selector.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfilesConfig {
    /// The profile each new session starts on. Empty = `local`.
    pub active: String,
}

impl Default for ProfilesConfig {
    fn default() -> Self {
        Self {
            active: DEFAULT_PROFILE.into(),
        }
    }
}

impl ProfilesConfig {
    /// `active` (lowercased: profile names are case-insensitive), or
    /// `local` when empty.
    pub fn starting_profile(&self) -> String {
        let a = self.active.trim();
        if a.is_empty() {
            DEFAULT_PROFILE.to_string()
        } else {
            a.to_ascii_lowercase()
        }
    }
}

/// `[http]` - the HTTP tab.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct HttpConfig {
    /// Re-read a linked Bruno folder when its files change (a watcher per
    /// session with the HTTP tab open). Off: `R` in the sidebar re-reads.
    pub watch_linked: bool,
    /// How the collections tree starts when the tab opens.
    pub tree_start: TreeStart,
    /// Each history entry keeps the response body up to this many KB
    /// (`http/history_body`); 0 keeps none.
    pub history_body_kb: usize,
    /// `[http.providers]`: the providers list in the sidebar.
    pub providers: ProvidersConfig,
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            watch_linked: false,
            tree_start: TreeStart::default(),
            history_body_kb: 256,
            providers: ProvidersConfig::default(),
        }
    }
}

/// `[http.providers]` - the HTTP sidebar's providers checkbox: provider
/// names and schemas read from Valkey; `Enter` on one fills the body of
/// the one `runprovider` request in place. Off while `valkey` or `prefix`
/// is empty. (A `url` key from 5.8.x is ignored: no `deny_unknown_fields`.)
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProvidersConfig {
    /// A Valkey connection alias (a stored `[manual]` connection, an
    /// `[aws]` cache by its cache name, or `profile` = the profile's own
    /// `VALKEY_URL` / `VALKEY_HOST`) or a bare `redis://` / `rediss://` URL.
    pub valkey: String,
    /// The key prefix the providers live under (`adaptv2:dev:`).
    pub prefix: String,
    /// The field (in a hash) or key suffix holding a provider's input
    /// schema (a JSON Schema, or a sample body).
    pub schema_field: String,
    /// The HTTP collection searched first for the `runprovider` request
    /// (every other collection is searched after it).
    pub collection: String,
    /// The collection-level header every provider request inherits, as
    /// `<header>: {{<header>}}`.
    pub header: String,
    /// The shared security context (a long JSON string): the runprovider
    /// request's collection's variable `<header>`, sent unless the request
    /// sets the header itself.
    pub security_context: String,
}

impl Default for ProvidersConfig {
    fn default() -> Self {
        Self {
            valkey: String::new(),
            prefix: String::new(),
            schema_field: "schema".into(),
            collection: "providers".into(),
            header: "security_context".into(),
            security_context: String::new(),
        }
    }
}

impl ProvidersConfig {
    /// The required keys still empty, in `valkey, prefix` order.
    pub fn missing(&self) -> Vec<&'static str> {
        [("valkey", &self.valkey), ("prefix", &self.prefix)]
            .into_iter()
            .filter(|(_, v)| v.trim().is_empty())
            .map(|(k, _)| k)
            .collect()
    }
}

/// `[http] tree_start`: the collections tree when the HTTP tab opens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TreeStart {
    /// Every collection and folder closed.
    #[default]
    Collapsed,
    /// Every collection and folder open.
    Open,
    /// As it was left: per collection, in `http/ui`.
    Remember,
}

/// `[cloud]` - the Cloud tab.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct CloudConfig {
    /// Let the tab put and delete (S3 objects, DynamoDB items). Off, the
    /// tab is read-only; on, every write still asks `y/n` first.
    pub allow_writes: bool,
    /// The Valkey view's `?` value search reads at most this many of the
    /// listed keys' values.
    pub value_search_max_keys: usize,
    /// The Lambda view's Logs section reads a function's last this many
    /// log lines (CloudWatch Logs `FilterLogEvents`).
    pub lambda_log_lines: usize,
    /// The Valkey view's `w` watch re-reads the keys (and the open
    /// value) every this many seconds. `0` = the toggle is off.
    pub valkey_watch_secs: u64,
}

impl Default for CloudConfig {
    fn default() -> Self {
        Self {
            allow_writes: false,
            value_search_max_keys: 2000,
            lambda_log_lines: 200,
            valkey_watch_secs: 5,
        }
    }
}

/// `[notes]` - the Notes tab.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct NotesConfig {
    /// A folder every note is also written to as
    /// `<vault>/<category path>/<slug>.md`, synced both ways (a file
    /// watcher on a worker). Empty = off.
    pub vault: String,
    /// Trashed notes older than this many days are purged when the tab
    /// starts. `0` = never purge.
    pub trash_days: u32,
    /// The category whose notes are templates (`n` offers them; the
    /// `daily` one seeds `<leader> d`).
    pub templates: String,
    /// The category a decision note (the `decision` template, the
    /// editor's `<leader> t d`, `kludge notes add --template decision`)
    /// is filed under.
    pub decisions_category: String,
}

impl Default for NotesConfig {
    fn default() -> Self {
        Self {
            vault: String::new(),
            trash_days: 30,
            templates: "templates".into(),
            decisions_category: "decisions".into(),
        }
    }
}

/// `[lsp]` — language-server lifecycle.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct LspConfig {
    /// Stop a `(language, root)` server after this many minutes with no
    /// open document; the next open starts it again. `0` = never.
    pub idle_shutdown_minutes: u64,
}

impl Default for LspConfig {
    fn default() -> Self {
        Self {
            idle_shutdown_minutes: 10,
        }
    }
}

impl LspConfig {
    /// The idle interval, `None` when servers never idle out.
    pub fn idle_shutdown(&self) -> Option<std::time::Duration> {
        (self.idle_shutdown_minutes > 0)
            .then(|| std::time::Duration::from_secs(self.idle_shutdown_minutes * 60))
    }
}

/// Default for `[ui] overlay_background`: no fill, overlays sit on
/// the terminal's own background like everything else kludge draws.
pub const DEFAULT_OVERLAY_BACKGROUND: &str = "none";

/// `[ui]` — shell-wide look knobs.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    /// Background every popup / overlay is filled with, as `#rrggbb`.
    /// `"none"` (the default, or empty) keeps overlays on the
    /// terminal's own background; set a colour for a transparent
    /// terminal, where a popup over whatever sits behind the window is
    /// hard to read.
    pub overlay_background: String,
    /// The tab order (the digit keys, `Tab` cycling, the optional tab
    /// bar), by tab name (case-insensitive): `editor`,
    /// `git`, `http`, `cloud`, `notes`, `settings`, `files` (alias
    /// `explorer`). Unknown names are ignored with a load warning; tabs
    /// not listed follow in `DEFAULT_TABS` order. Read when a session
    /// starts.
    pub tabs: Vec<String>,
    /// `q` asks before it quits (standalone) or ends the session (under
    /// the daemon): `y` / a second `q` confirms, any other key stays.
    /// `false` quits at once.
    pub confirm_quit: bool,
    /// Draw the old tab bar across the top (`N name` per tab, the profile,
    /// the wordmark). `false` (the default): no top bar - tabs are reached
    /// with `<leader> <leader> <letter>` / digits, and a one-line status
    /// row at the very bottom shows the profile and the tab in front.
    pub tab_bar: bool,
    /// External markdown viewer (`mdx`, the default; `glow -p`, ...): `O`
    /// in Files / Notes and `:preview!` in the Editor run `<viewer>
    /// <path>` in the user's terminal, and kludge comes back when it
    /// exits. Not on `PATH`: the OS opener (`open` / `xdg-open`)
    /// instead. Empty: the OS opener only; a GUI app goes through the
    /// opener form (`open -a Typora`), which runs detached.
    pub markdown_viewer: String,
    /// Once a day the server asks the install checkout's remote for its
    /// tags (`git ls-remote --tags`, on a worker) and, when a newer
    /// `vX.Y.Z` than the running one exists, puts a one-line upgrade hint
    /// on the status row until dismissed. `false`: never asks.
    pub update_check: bool,
    /// The remote the update check asks (a URL or a path). Empty: the
    /// `origin` of the checkout `scripts/install.sh` recorded in
    /// `~/.kludge/install.json`.
    pub update_remote: String,
}

/// Default for `[ui] markdown_viewer`.
pub const DEFAULT_MARKDOWN_VIEWER: &str = "mdx";

/// Default for `[ui] tabs`: every tab kludge knows, in the default order.
pub const DEFAULT_TABS: [&str; 7] = [
    "editor", "git", "http", "cloud", "notes", "settings", "files",
];

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            overlay_background: DEFAULT_OVERLAY_BACKGROUND.into(),
            tabs: DEFAULT_TABS.iter().map(|s| s.to_string()).collect(),
            confirm_quit: true,
            tab_bar: false,
            markdown_viewer: DEFAULT_MARKDOWN_VIEWER.into(),
            update_check: true,
            update_remote: String::new(),
        }
    }
}

/// One `[ui] tabs` entry as a `DEFAULT_TABS` name, if it is one.
fn canonical_tab(name: &str) -> Option<&'static str> {
    let n = name.trim().to_ascii_lowercase();
    if n == "explorer" {
        return Some("files");
    }
    DEFAULT_TABS.iter().copied().find(|t| *t == n)
}

impl UiConfig {
    /// `tabs` resolved: every `DEFAULT_TABS` name exactly once, the
    /// listed ones first in their order, the rest after in the default
    /// order. Unknown and repeated names are skipped (`warnings` says
    /// which). A build without a tab just doesn't place it.
    pub fn tab_order(&self) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = Vec::new();
        for t in self.tabs.iter().filter_map(|n| canonical_tab(n)) {
            if !out.contains(&t) {
                out.push(t);
            }
        }
        for t in DEFAULT_TABS {
            if !out.contains(&t) {
                out.push(t);
            }
        }
        out
    }

    /// Complaints about `[ui]` values that parse but mean nothing.
    pub fn warnings(&self) -> Vec<String> {
        let mut out = Vec::new();
        for n in &self.tabs {
            if canonical_tab(n).is_some() {
                continue;
            }
            if n.trim().eq_ignore_ascii_case("db") {
                out.push(
                    "[ui] tabs: \"db\" is a view inside the Notes tab now (H / L there) - ignored"
                        .into(),
                );
            } else {
                out.push(format!(
                    "[ui] tabs: unknown tab \"{n}\" ignored (known: {})",
                    DEFAULT_TABS.join(", ")
                ));
            }
        }
        out
    }

    /// `overlay_background` as RGB; `None` for `"none"`, empty, or an
    /// unparseable value.
    pub fn overlay_rgb(&self) -> Option<(u8, u8, u8)> {
        parse_hex_rgb(&self.overlay_background)
    }
}

/// Parse `#rrggbb` (the `#` optional) into RGB.
pub fn parse_hex_rgb(s: &str) -> Option<(u8, u8, u8)> {
    let s = s.trim();
    let hex = s.strip_prefix('#').unwrap_or(s);
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some((byte(0)?, byte(2)?, byte(4)?))
}

/// `[search]` — the shell's workspace search modal.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchConfig {
    /// Agent (an `[[agents]]` name) that answers the modal's Ask mode.
    /// Empty = `Config::default_agent()`.
    pub ask_agent: String,
    /// Gitignore-syntax patterns, relative to the root being searched,
    /// that the modal's Files / Text modes and the coder index's
    /// `!index` walk skip (on top of `.gitignore` and the root's own
    /// `.kludge/search-ignore`). Empty by default.
    pub exclude: Vec<String>,
    /// The token budget the modal's RAG and Ask modes pack the graph
    /// neighbourhood to at open (`=` / `-` change it per open). `0` =
    /// `[chat] rag_budget_tokens`.
    pub rag_budget_tokens: usize,
}

/// Role-keyed routing overrides. `[policy.roles.<role>]` pins both
/// the agent and the model for a given role tag. Roles match the
/// `roles = [...]` lists in `[[agents]]` — `plan`, `code`, `review`,
/// `commit`, … — so a `RoleBinding { agent = "claude", model = "opus" }`
/// under `[policy.roles.review]` makes every `review`-routed request
/// resolve to claude/opus regardless of agent-level defaults.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PolicyConfig {
    pub roles: BTreeMap<String, RoleBinding>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RoleBinding {
    /// Agent name (must match an entry in `[[agents]]`).
    pub agent: String,
    /// Model id or alias on that agent. Empty falls back to the
    /// agent's `default_model` / `model`.
    pub model: String,
    /// Per-binding confirmation override — useful when the named
    /// model is normally auto-confirm but you want a guard for this
    /// specific role (or vice versa).
    pub confirm: Option<bool>,
}

/// Picks which profile overlay to merge onto the base config at load time.
/// `$KLUDGE_PROFILE` takes precedence over `[profile] active` so users can
/// flip profiles per-shell without editing the file.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfileConfig {
    /// Profile name: the overlay is the `profile:<active>` document.
    /// Empty = no overlay.
    pub active: String,
    /// Explicit directory of `<name>.toml` overlay files (tilde-expanded).
    /// Empty (the default) = overlays live in the config store.
    pub dir: String,
}

/// Reusable HTTP plumbing for agents and embedders that hit a remote
/// endpoint. Every field has an env-var fallback so leaving the block empty
/// does the right thing on a stock machine. Designed to be embedded inside
/// per-agent or per-embedder config sections — the agent/embedder merges
/// its local block on top of the top-level `[network]` to produce its
/// effective config. Its `Debug` names the extra headers' keys only and
/// hides a password in the proxy URL ([`url_for_debug`]).
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NetworkConfig {
    /// HTTP(S) proxy URL. Empty = honor `HTTPS_PROXY` / `HTTP_PROXY` env.
    pub proxy: String,
    /// Path to a PEM bundle of additional roots (e.g. corp MITM CA).
    /// Empty = honor `SSL_CERT_FILE` env / system roots.
    pub ca_bundle: String,
    /// Per-request timeout in ms. 0 = backend-default.
    pub timeout_ms: u64,
    /// Extra headers injected on every request. Values may reference env
    /// vars as `${VAR_NAME}`; missing vars resolve to empty string.
    pub extra_headers: BTreeMap<String, String>,
}

impl std::fmt::Debug for NetworkConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NetworkConfig")
            .field("proxy", &url_for_debug(&self.proxy))
            .field("ca_bundle", &self.ca_bundle)
            .field("timeout_ms", &self.timeout_ms)
            .field("extra_headers", &KeysOnly(&self.extra_headers))
            .finish()
    }
}

/// `Debug` of a map whose values may be secrets (headers, an agent's
/// env): its keys only.
struct KeysOnly<'a>(&'a BTreeMap<String, String>);

impl std::fmt::Debug for KeysOnly<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

/// Why a bearer token / API key must not go to `url`: plain `http://` to a
/// host that is not this machine (`localhost`, `127.0.0.1`, `[::1]`), where
/// anything on the path reads it. `None`: `https://`, or loopback.
pub fn token_over_plain_http(url: &str) -> Option<String> {
    let rest = url.trim().strip_prefix("http://")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = if let Some(v6) = host_port.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host == "::1"
        || host.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| ip.is_loopback());
    (!loopback).then(|| {
        format!(
            "refusing to send a token over plain http to {host} - use https:// (http is allowed for localhost only)"
        )
    })
}

/// `url` with its userinfo hidden, for a `Debug` or a log line: the
/// password of `scheme://user:password@host` becomes `********`, and a
/// lone `scheme://userinfo@host` (often a token: `https://<token>@host`)
/// is hidden whole. A URL without userinfo is returned as is.
pub fn url_for_debug(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(auth_end);
    let Some((userinfo, host)) = authority.rsplit_once('@') else {
        return url.to_string();
    };
    match userinfo.split_once(':') {
        Some((user, _)) => format!("{scheme}://{user}:********@{host}{tail}"),
        None => format!("{scheme}://********@{host}{tail}"),
    }
}

impl NetworkConfig {
    /// Merge `local` on top of `self` — local non-empty fields win; empty
    /// fields fall through. Extra headers are unioned with `local` keys
    /// overriding.
    pub fn overlay(&self, local: &NetworkConfig) -> NetworkConfig {
        let mut out = self.clone();
        if !local.proxy.is_empty() {
            out.proxy = local.proxy.clone();
        }
        if !local.ca_bundle.is_empty() {
            out.ca_bundle = local.ca_bundle.clone();
        }
        if local.timeout_ms != 0 {
            out.timeout_ms = local.timeout_ms;
        }
        for (k, v) in &local.extra_headers {
            out.extra_headers.insert(k.clone(), v.clone());
        }
        out
    }

    /// Resolve `${VAR}` placeholders in header values against the process
    /// environment. Returns a fresh map; the original config is unchanged.
    pub fn resolved_headers(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for (k, v) in &self.extra_headers {
            out.insert(k.clone(), expand_env(v));
        }
        out
    }
}

/// Expand `${NAME}` placeholders against the process env. Missing vars
/// resolve to empty string. No escaping today — the use case is corp
/// header values, not arbitrary user input.
fn expand_env(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find('}') {
            let name = &after[..end];
            out.push_str(&std::env::var(name).unwrap_or_default());
            rest = &after[end + 1..];
        } else {
            out.push_str(&rest[start..]);
            return out;
        }
    }
    out.push_str(rest);
    out
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorConfig {
    /// Leader key for pane navigation in the Editor tab. `"space"` (default)
    /// or any single-char string. Leader is only intercepted in NORMAL mode
    /// when followed by a leader-aware key (`h/j/k/l`/`z`).
    pub leader: String,
    /// `"absolute"` (default), `"relative"`, or `"off"`. Controls the
    /// gutter shown next to each buffer.
    pub line_numbers: String,
    /// Idle delay, in milliseconds, before a pending chord prefix opens
    /// the which-key sheet. `0` opens it at once; a chord typed faster
    /// than this never shows it. Default 300.
    pub which_key_delay_ms: u64,
    /// Whitespace glyphs: `"none"` / `"boundary"` (default) /
    /// `"trailing"` / `"selection"` / `"all"`.
    pub render_whitespace: String,
    /// Indent guides in leading whitespace: a shaded column under the
    /// whitespace dots, a `│` where no dot is drawn.
    pub indent_guides: bool,
    /// Draw whitespace as `·` / `→` rather than ASCII `.` / `>`. Off by
    /// default: those are ambiguous-width and shift the pane border in
    /// terminals that give them two cells.
    #[serde(default)]
    pub unicode_whitespace_glyphs: bool,
    /// `"auto"` (first indented line decides) or a column count.
    pub indent_width: String,
    /// Band the cursor's row in the focused pane.
    pub cursor_line: bool,
    /// Flag trailing whitespace with a dark-red background.
    pub trailing_whitespace: bool,
    /// Colour `()[]{}` by nesting depth.
    pub bracket_pairs: bool,
    /// Columns to tint as ruler guides. Empty (the default) disables them.
    pub rulers: Vec<u16>,
    /// Cells a tab occupies. Matches edtui's own default of 2.
    pub tab_width: usize,
    /// Wrap long lines instead of scrolling horizontally.
    pub wrap: bool,
    /// Show `+` / `-` fold markers in the gutter, left of the line
    /// numbers. Folding itself (`za` / `zo` / `zc` …) works either way.
    pub fold_gutter: bool,
    /// Minutes a session may sit with no client attached before its tabs
    /// drop their render caches (syntax spans, bracket tables, previews).
    /// They rebuild on the first frame after reattach. `0` = never.
    pub detached_shed_minutes: u64,
    /// Indent new lines on Enter / `o` / `O` (copy the indent, one more
    /// after `{ ( [`, or `:` in Python / YAML; `{|}` splits in three).
    pub auto_indent: bool,
    /// Insert the closing `) ] } " ' \`` as the opener is typed; type over
    /// it, Backspace removes an empty pair.
    pub auto_pairs: bool,
    /// LSP formatting after `:w`: `true`, `false`, or a list of
    /// extensions (`["rs", "py"]`).
    pub format_on_save: FormatOnSave,
    /// Ask the language server for inlay hints (`: Type`, `name:`) and
    /// draw them, dim, after the line (`<leader> r h` toggles).
    pub inlay_hints: bool,
    /// The line's first diagnostic as dim text after it: `"eol"` or
    /// `"off"` (`<leader> r v` toggles).
    pub diagnostic_text: String,
    /// Git signs in the gutter (`+ ~ _`) and the `<leader> g` hunk keys.
    pub git_signs: bool,
    /// Rows kept between the cursor and the pane's top / bottom edge.
    pub scrolloff: usize,
    /// Trim trailing whitespace on `:w` (`:set tt`). An `.editorconfig`
    /// `trim_trailing_whitespace` wins.
    pub trim_trailing: bool,
    /// Files bigger than this (KiB) open in plain mode: no syntax, LSP,
    /// inlay hints, git signs or bracket colours (`:set lsp` re-enables).
    /// `0` never.
    pub large_file_kb: u64,
    /// Syntax colour scheme: `dracula`, `github-dark`, `github-light`,
    /// `solarized-dark`, `solarized-light`, `gruvbox-dark`, another bat
    /// theme name, or a path to a `.tmTheme`. The UI keeps the terminal's
    /// palette.
    pub theme: String,
    /// Apply `.editorconfig` files (indent, tab width, save rules).
    pub editorconfig: bool,
    /// Wrapped lines continue at their indent (vim's `breakindent`).
    pub breakindent: bool,
    /// Band the cursor's column (`:set cuc`).
    pub cursor_column: bool,
    /// `gq` reflows to this many columns (every editable buffer; the
    /// Editor reads it from here, the other hosts use the default 80).
    pub textwidth: usize,
    /// Rows the debug panel opens with (at least 6). `=` / `-` in a
    /// focused panel pane change it for the session.
    pub debug_panel_height: u16,
    /// `2 notes`, dim, at the end of a definition line that notes link
    /// (`[[repo:path#symbol]]`, the `notes/code_links` table). Off by
    /// default.
    pub note_links: bool,
}

/// `[editor] format_on_save`: off, on for every file, or on for the
/// listed extensions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FormatOnSave {
    All(bool),
    Exts(Vec<String>),
}

impl Default for FormatOnSave {
    fn default() -> Self {
        Self::All(false)
    }
}

impl FormatOnSave {
    /// Whether a file with extension `ext` is formatted on save.
    pub fn applies_to(&self, ext: Option<&str>) -> bool {
        match self {
            Self::All(on) => *on,
            Self::Exts(list) => ext.is_some_and(|e| {
                list.iter()
                    .any(|x| x.trim_start_matches('.').eq_ignore_ascii_case(e))
            }),
        }
    }
}

impl EditorConfig {
    /// The detached-shed interval, `None` when sessions never shed.
    pub fn detached_shed(&self) -> Option<std::time::Duration> {
        (self.detached_shed_minutes > 0)
            .then(|| std::time::Duration::from_secs(self.detached_shed_minutes * 60))
    }
}

/// Fallback for `[editor] which_key_delay_ms`, in milliseconds.
pub const DEFAULT_WHICH_KEY_DELAY_MS: u64 = 300;

impl Default for EditorConfig {
    fn default() -> Self {
        Self {
            leader: "space".into(),
            line_numbers: "absolute".into(),
            which_key_delay_ms: DEFAULT_WHICH_KEY_DELAY_MS,
            render_whitespace: "boundary".into(),
            indent_guides: true,
            unicode_whitespace_glyphs: false,
            indent_width: "auto".into(),
            cursor_line: true,
            trailing_whitespace: true,
            bracket_pairs: true,
            rulers: Vec::new(),
            tab_width: 2,
            wrap: true,
            fold_gutter: true,
            detached_shed_minutes: 5,
            auto_indent: true,
            auto_pairs: true,
            format_on_save: FormatOnSave::default(),
            inlay_hints: true,
            diagnostic_text: "eol".into(),
            git_signs: true,
            scrolloff: 4,
            trim_trailing: false,
            large_file_kb: 2048,
            theme: "dracula".into(),
            editorconfig: true,
            breakindent: true,
            cursor_column: false,
            textwidth: 80,
            debug_panel_height: 14,
            note_links: false,
        }
    }
}

impl EditorConfig {
    pub fn leader_char(&self) -> char {
        match self.leader.as_str() {
            "space" | "Space" | " " => ' ',
            s => s.chars().next().unwrap_or(' '),
        }
    }

    /// Complaints about values that parse as TOML but mean nothing.
    /// The Editor tab falls back to the documented default for each.
    pub fn warnings(&self) -> Vec<String> {
        let mut out = Vec::new();
        const MODES: [&str; 6] = ["none", "off", "boundary", "trailing", "selection", "all"];
        let mode = self.render_whitespace.trim().to_ascii_lowercase();
        if !MODES.contains(&mode.as_str()) {
            out.push(format!(
                "[editor] render_whitespace = \"{}\" is not one of none/boundary/trailing/selection/all - using boundary",
                self.render_whitespace
            ));
        }
        let iw = self.indent_width.trim();
        if !iw.eq_ignore_ascii_case("auto") && iw.parse::<usize>().ok().filter(|n| *n > 0).is_none()
        {
            out.push(format!(
                "[editor] indent_width = \"{iw}\" is not \"auto\" or a positive integer - using auto"
            ));
        }
        if self.tab_width == 0 {
            out.push("[editor] tab_width = 0 is not usable - using 2".into());
        }
        let dt = self.diagnostic_text.trim().to_ascii_lowercase();
        if dt != "eol" && dt != "off" {
            out.push(format!(
                "[editor] diagnostic_text = \"{}\" is not \"eol\" or \"off\" - using eol",
                self.diagnostic_text
            ));
        }
        out
    }

    /// `diagnostic_text = "eol"` (anything but `"off"`).
    pub fn diagnostic_eol(&self) -> bool {
        !self.diagnostic_text.trim().eq_ignore_ascii_case("off")
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ExplorerConfig {
    /// Image protocol override for the Files-tab preview pane.
    /// `"auto"` (default) — query the terminal via ratatui-image. The
    /// query is fragile inside multiplexers like Zellij that don't
    /// passthrough kitty/sixel capability probes, in which case
    /// detection falls back to halfblocks (colored unicode-block
    /// rendering, like yazi's chafa). Set explicitly when you know
    /// your terminal supports a particular protocol and detection
    /// is misfiring: `"kitty"`, `"sixel"`, `"iterm2"`, or
    /// `"halfblocks"` to force the universal cell-based fallback.
    pub image_protocol: String,
}

impl Default for ExplorerConfig {
    fn default() -> Self {
        Self {
            image_protocol: "auto".into(),
        }
    }
}

/// `[files]` - the Files tab.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct FilesConfig {
    /// `dd` / `D` move to the OS trash (macOS `~/.Trash`, the XDG trash
    /// elsewhere); `X` is the permanent delete. `false`: `dd` / `D`
    /// delete for good too (after the y / n confirm).
    pub trash: bool,
    /// The listing's starting sort: `name` (default), `modified`, `size`
    /// or `extension`. Directories always come first; `s` cycles and `S`
    /// reverses in the tab.
    pub sort: String,
}

impl Default for FilesConfig {
    fn default() -> Self {
        Self {
            trash: true,
            sort: "name".into(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct GitConfig {
    /// Root dirs to scan one level down for `.git` repos. Tilde-prefixed
    /// paths are expanded against `$HOME` at load time. Empty list means
    /// the Git tab will render an error directing the user here.
    pub repos: Vec<String>,
    /// Custom commands (`[[git.commands]]`): a plain key in the Git tab
    /// runs `command` with `{sha}` / `{branch}` / `{file}` filled in.
    pub commands: Vec<GitCommand>,
}

/// One `[git] commands` entry: `key` (one plain character) runs
/// `command` through `sh -c` in the repo, from the panes its
/// placeholders name (`{sha}` Log, `{branch}` Branches, `{file}`
/// Status; every list pane with none). `confirm` asks `y/N` first. A
/// key that collides with a built-in is reported and skipped.
#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(default)]
pub struct GitCommand {
    pub key: String,
    pub name: String,
    pub command: String,
    pub confirm: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct CoderConfig {
    pub enabled: bool,
    /// The Editor indexes a project root (a `.git` / `.kludge` / `.hg` /
    /// `.svn` folder) the first time it opens a file there; never a file
    /// outside one. `!index` / `kludge kg index` are unaffected.
    pub auto_index: bool,
    pub top_k: usize,
    pub step_top_k: usize,
    /// Parsed and ignored since 5.0 (the hybrid search covers what the
    /// symbol-mining second hop did); kept so old configs still load.
    pub multihop_retrieval: bool,
    /// Cap on the `!agent` planner's retrieved context (the code graph
    /// around the request, packed cheapest-first), in estimated tokens.
    /// `0` = no cap.
    pub plan_budget_tokens: usize,
    /// The same cap for each step's coder prompt.
    pub step_budget_tokens: usize,
    pub roles: CoderRoles,
    pub index: CoderIndexConfig,
    pub test: CoderTestConfig,
    pub iteration: CoderIterationConfig,
    /// Configuration for the `<leader> t s` test+ship workflow.
    /// See `crates/kludge-agents/src/coder/profile.rs` for how the
    /// fields are consumed.
    pub ship: CoderShipConfig,
}

/// `[coder.ship]` — per-repo overrides + cost/latency knobs for
/// the `!ship` command (Phase 2 of the test+ship plan).
///
/// Field semantics:
///
/// - `test` / `format` / `pre_commit`: when `Some`, the field
///   short-circuits the derivation pipeline. An explicit empty Vec
///   disables that step.
/// - `mode`: routes prompt + retrieval cost. `"fast"` (default)
///   skips multi-hop and the reviewer pass — sized for cheap
///   copilot / ollama models. `"balanced"` runs the full coder
///   loop with single-hop retrieval. `"thorough"` enables LLM
///   profile derivation and multi-hop. v1 reads the value but
///   only the `fast` branch differentiates; other modes inherit
///   today's defaults.
/// - `llm_derive_profile`: opt-in LLM fallback for the
///   `ProjectProfile` derivation when heuristics don't cover it.
///   Off by default so the routine path never spends a token.
/// - `llm_derive_timeout_ms`: hard timeout on the derivation
///   call; on expiry we log to dap.log and fall back to the
///   marker table.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CoderShipConfig {
    pub test: Option<Vec<String>>,
    pub format: Option<Vec<String>>,
    pub pre_commit: Option<Vec<String>>,
    pub mode: Option<String>,
    pub llm_derive_profile: bool,
    pub llm_derive_timeout_ms: u64,
    pub prompt_template: Option<String>,
    /// The agent that drafts the Git tab ship pipeline's commit message
    /// and PR text; unset, the default agent. No agent at all: the
    /// editors open empty.
    pub draft_agent: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CoderRoles {
    pub planner: Option<String>,
    pub coder: Option<String>,
    pub reviewer: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct CoderIndexConfig {
    pub chunk_lines: usize,
    pub chunk_overlap: usize,
    pub exclude: Vec<String>,
    pub respect_gitignore: bool,
    pub max_file_bytes: u64,
    /// Cap on the number of directory-tree lines included in the
    /// planner's prompt. `0` means "no cap" — send the whole tree, no
    /// matter how large the repo is. Mostly relevant when you have a
    /// model with a tight context window; large frontier models can
    /// take the full tree fine.
    pub max_dir_map_lines: usize,
    /// Cap on the number of directory-tree lines printed in response
    /// to `!tree` in chat. `0` means no cap. Independent from the
    /// planner cap above.
    pub max_dir_map_chat_lines: usize,
    /// Roots `!index --all` / `kludge kg index --all` cover besides the
    /// ones already indexed (absolute, `~/` allowed). Empty by default.
    pub roots: Vec<String>,
    /// Re-index a root on the server when its checked-out branch moves
    /// (`.git/HEAD`, the ref it names, `packed-refs`; polled every 30
    /// s). Default on.
    pub watch_git: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct CoderTestConfig {
    pub command: Vec<String>,
    pub timeout_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct CoderIterationConfig {
    pub max_steps_total: usize,
    pub max_retries_per_step: usize,
    pub fail_open: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatConfig {
    pub default_routing: String,
    pub attach_active_tab: bool,
    pub max_tokens: u32,
    pub plan_temperature: f32,
    pub broadcast_strategy: String,
    pub broadcast_threshold: f32,
    /// Number of RAG chunks to inject as an `Attachment::Text`
    /// for `help`-role agents (today: ollama). 0 disables RAG
    /// augmentation entirely. Tune higher for more grounded
    /// answers at the cost of context-budget burn.
    pub rag_top_k: usize,
    /// Multiplier applied to a chunk's recency score (0..=1)
    /// when blending with cosine similarity. `0.0` = pure
    /// cosine; `1.0` = recency dominates ties. Recency is
    /// `decay(now − mtime)` over `rag_recency_half_life_days`.
    pub rag_recency_weight: f32,
    /// Half-life (days) for recency decay. After this many days
    /// a file's recency score is 0.5; after 2× it's 0.25; etc.
    /// 0 disables the recency boost regardless of `rag_recency_weight`.
    pub rag_recency_half_life_days: f32,
    /// Cap on the RAG attachment, in estimated tokens (`chars / 3.5`,
    /// the header lines included): the chunk that would pass it, and
    /// every one after, is left out. `0` = no cap. Sized for an 8k
    /// window with room for the question and the answer.
    pub rag_budget_tokens: usize,
    /// Cap on `!design`'s pack (the code graph around the question), in
    /// estimated tokens: cut cheapest-first, the counts shown before
    /// anything is sent. `0` = no cap.
    pub design_budget_tokens: usize,
    /// Cap on `!why <symbol> --explain`'s pack (the card, the linked
    /// decisions, the symbol's code), in estimated tokens. `0` = no cap.
    pub why_explain_budget_tokens: usize,
    /// The agent `!design` asks; empty = routed like any turn.
    pub design_agent: String,
    /// `[[chat.help_docs]]`: other tools whose markdown docs a `help =
    /// "retrieved"` agent also answers from (read from disk on the chat's
    /// prepare worker). Empty by default: kludge's own corpus only.
    pub help_docs: Vec<HelpDocs>,
}

/// One `[[chat.help_docs]]` table: a tool the local help chat answers
/// for, from its own docs on disk.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(default)]
pub struct HelpDocs {
    /// Lowercase `[a-z0-9-]+`, unique, not `kludge`: every chunk's heading
    /// and source starts with it.
    pub name: String,
    /// One line on what the tool is, for the fixed system prompt.
    pub about: String,
    /// Files, or directories whose `*.md` files are taken (one level,
    /// sorted; `CHANGELOG*`, `CLAUDE.md` and dot-files skipped). Absolute
    /// or `~/`-relative: the server has no meaningful cwd.
    pub docs: Vec<String>,
}

impl HelpDocs {
    /// `docs` with `~` expanded to `$HOME`.
    pub fn resolved_docs(&self) -> Vec<PathBuf> {
        self.docs
            .iter()
            .map(|d| match d.trim() {
                "~" => std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("~")),
                t => expand_tilde(t),
            })
            .collect()
    }
}

/// A `[[chat.help_docs]]` table's problem: which table (0-based), the
/// offending value (to find its line) and what is wrong.
struct HelpDocsError {
    index: usize,
    needle: String,
    message: String,
}

/// Check `[[chat.help_docs]]`: names lowercase `[a-z0-9-]+`, unique, not
/// `kludge`; every path absolute or `~/`.
fn validate_help_docs(docs: &[HelpDocs]) -> Result<(), HelpDocsError> {
    let mut seen: Vec<&str> = Vec::new();
    for (i, d) in docs.iter().enumerate() {
        let name = d.name.as_str();
        let err = |needle: &str, message: String| HelpDocsError {
            index: i,
            needle: needle.to_string(),
            message,
        };
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(err(
                name,
                format!("name \"{name}\" must be lowercase letters, digits and `-`"),
            ));
        }
        if name == "kludge" {
            return Err(err(
                name,
                "name \"kludge\" is taken: kludge's own docs are always in".into(),
            ));
        }
        if seen.contains(&name) {
            return Err(err(name, format!("name \"{name}\" is used twice")));
        }
        seen.push(name);
        for p in &d.docs {
            let t = p.trim();
            if !(t.starts_with('/') || t == "~" || t.starts_with("~/")) {
                return Err(err(
                    p,
                    format!(
                        "docs path \"{p}\" is relative: start it with / or ~/ (the server has no working directory)"
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// The 1-based line of a `[[chat.help_docs]]` problem in `text`: the line
/// holding its value inside the table, else the table's header, else the
/// first line holding the value.
fn help_docs_line(text: &str, e: &HelpDocsError) -> Option<usize> {
    let lines: Vec<&str> = text.lines().collect();
    let header = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| {
            let t: String = l.chars().filter(|c| !c.is_whitespace()).collect();
            t.starts_with("[[chat.help_docs]]")
        })
        .map(|(n, _)| n)
        .nth(e.index);
    let quoted = format!("\"{}\"", e.needle);
    let holds = |l: &str| !e.needle.is_empty() && l.contains(&quoted);
    match header {
        Some(h) => {
            let end = lines[h + 1..]
                .iter()
                .position(|l| l.trim_start().starts_with('['))
                .map_or(lines.len(), |k| h + 1 + k);
            Some((h + 1..end).find(|&n| holds(lines[n])).unwrap_or(h) + 1)
        }
        None => lines.iter().position(|l| holds(l)).map(|n| n + 1),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct RouterConfig {
    pub mode: String,
    pub fallback: String,
    pub embeddings: EmbeddingsConfig,
    /// `[router.local]`: the in-process LLM behind `kind = "local"`
    /// agents. Absent in an older document: the defaults (no model).
    pub local: LocalLlmConfig,
}

/// The in-process LLM (`[router.local]`) that agents of `kind = "local"`
/// run on: which GGUF, where it comes from, how long it stays loaded, and
/// the Git tab's size routing for it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct LocalLlmConfig {
    /// Model directory name: the GGUF is `<models>/llm/<model>/model.gguf`
    /// (default [`LOCAL_MODEL`], the `models-v3` release's; while that is
    /// not installed an earlier default stands in, [`resolve_named_model`]). Empty (and
    /// `path` empty) or a missing file = no model; a local agent says so
    /// and the next holder of the role answers.
    pub model: String,
    /// A GGUF path used instead of the `model` directory (tilde-expanded).
    pub path: String,
    /// GitHub repo holding the model release.
    pub release_repo: String,
    /// Release tag carrying the model.
    pub release_tag: String,
    /// The release's asset file(s), in order: a model over GitHub's 2 GiB
    /// asset limit is split into parts, joined on fetch.
    pub release_asset: Vec<String>,
    /// SHA-256 of the whole asset (the parts joined). Empty = no check.
    pub sha256: String,
    /// Minutes the model may sit unused before it is dropped (0 = keep).
    pub idle_unload_minutes: u64,
    /// Most tokens one reply may generate.
    pub max_tokens: usize,
    /// The K/V window (prompt plus reply), in tokens.
    pub ctx: usize,
    /// CPU threads for the portable path (0 = one per core).
    pub threads: usize,
    /// `"auto"` (Metal when it starts, else the CPU), `"cpu"` or `"metal"`.
    pub compute: String,
    /// A local holder of the `commit` / `pr_comment` role is skipped (when
    /// another holder follows: the frontier) for a change with more
    /// changed lines than this, counted after secret files are withheld,
    /// identical hunks collapse and lockfiles, generated (`*.min.js`,
    /// `*.map`, `*.snap`) and binary files are left out. Also the top of
    /// the PR sets' "mid" bucket (`kludge slm dataset --set pr`). 0 = no
    /// limit. Reads the pre-7.2 `max_changed_lines` too.
    #[serde(alias = "max_changed_lines")]
    pub max_change_lines: usize,
    /// A local chat turn whose message is longer than this (estimated:
    /// chars / 4) goes to `[router] fallback`.
    pub max_prompt_tokens: usize,
    /// A local PR description or review draft naming a file or identifier
    /// that is in neither the diff nor its `--stat` is not shown: the next
    /// holder of the role drafts it once more (none: the local draft with
    /// a warning naming them).
    pub pr_guard: bool,
    /// Diff lines the local agent's commit prompt carries (50 per file);
    /// Copilot's prompt keeps the tab's 800.
    pub commit_budget: usize,
    /// Estimated tokens (chars / 3.5) of key-reference and guide excerpts
    /// a `help = "retrieved"` agent's chat turn carries.
    pub chat_budget_tokens: usize,
    /// Code RAG (`[chat] rag_*`) for a local agent's chat turn, packed to
    /// this many estimated tokens; 0 = none.
    pub chat_rag_tokens: usize,
}

/// `[router.local] model`'s default: the trained model the `models-v3`
/// release publishes.
pub const LOCAL_MODEL: &str = "llama3.2-3b-v3";
/// `[router.local] release_asset`'s default: one file, the tarball
/// holding `model.gguf`, its LICENSE and SOURCE.
pub const LOCAL_ASSET: &str = "llama3.2-3b-v3.tar.gz";
/// `[router.local] sha256`'s default: the whole tarball's.
pub const LOCAL_SHA256: &str = "ca7e038105cdcb7dc47c00a737ef7ee14c6b13e18a407a7c55f4b5a7be47240c";
/// The earlier published defaults of [`LOCAL_MODEL`], newest first: one stands in while the default is not installed.
pub const LOCAL_PREVIOUS: &[&str] = &["llama3.2-3b-v2"];

/// The published local model trained for PR descriptions and review
/// comments (`models-v4`): a second `kind = "local"` agent names it as its
/// `model` and holds `pr_comment`; [`LOCAL_MODEL`] stays the help / commit model.
pub const LOCAL_PR_MODEL: &str = "llama3.2-3b-v4";

/// One local model a `models-v*` release publishes: where
/// `kludge fetch-models --llm` gets it and the sha256 it must have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PublishedLocal {
    /// The model directory name: `<models>/llm/<name>/model.gguf`.
    pub name: &'static str,
    /// The release tag carrying it (in `[router.local] release_repo`).
    pub release_tag: &'static str,
    /// The release's one asset: a tarball holding `model.gguf`, LICENSE, SOURCE.
    pub asset: &'static str,
    /// SHA-256 of the whole asset.
    pub sha256: &'static str,
}

/// Every published local model, oldest first: [`LOCAL_MODEL`] (`models-v3`)
/// and [`LOCAL_PR_MODEL`] (`models-v4`).
pub const PUBLISHED_LOCAL: &[PublishedLocal] = &[
    PublishedLocal {
        name: LOCAL_MODEL,
        release_tag: "models-v3",
        asset: LOCAL_ASSET,
        sha256: LOCAL_SHA256,
    },
    PublishedLocal {
        name: LOCAL_PR_MODEL,
        release_tag: "models-v4",
        asset: "llama3.2-3b-v4.tar.gz",
        sha256: "7912073b4aeefc212d5a6ae91f4cd068451dc8343dc46b7ca8ea87de74a0ade0",
    },
];

/// The published local model of that directory name, if one is.
pub fn published_local(name: &str) -> Option<&'static PublishedLocal> {
    PUBLISHED_LOCAL.iter().find(|p| p.name == name.trim())
}

/// A local model's GGUF resolved against the models directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalModelPath {
    /// The GGUF a turn loads.
    pub path: PathBuf,
    /// `Some(LOCAL_MODEL)` when the default is not installed and an
    /// earlier default ([`LOCAL_PREVIOUS`]) stands in for it.
    pub stands_in_for: Option<&'static str>,
}

/// `<models_dir>/llm/<name>/model.gguf`, except for the built-in default
/// [`LOCAL_MODEL`] while its file is missing: then the newest
/// [`LOCAL_PREVIOUS`] model whose file exists (none: the default's path,
/// so the turn's "no model" error stays the default's).
pub fn resolve_named_model(models_dir: &std::path::Path, name: &str) -> LocalModelPath {
    let gguf = |m: &str| models_dir.join("llm").join(m).join("model.gguf");
    let path = gguf(name);
    let stand_in = (name == LOCAL_MODEL && !path.is_file())
        .then(|| LOCAL_PREVIOUS.iter().map(|m| gguf(m)).find(|p| p.is_file()))
        .flatten();
    match stand_in {
        Some(p) => LocalModelPath {
            path: p,
            stands_in_for: Some(LOCAL_MODEL),
        },
        None => LocalModelPath {
            path,
            stands_in_for: None,
        },
    }
}

impl Default for LocalLlmConfig {
    fn default() -> Self {
        Self {
            model: LOCAL_MODEL.into(),
            path: String::new(),
            release_repo: "dhishumb/kludge".into(),
            release_tag: "models-v3".into(),
            release_asset: vec![LOCAL_ASSET.into()],
            sha256: LOCAL_SHA256.into(),
            idle_unload_minutes: 15,
            max_tokens: 512,
            ctx: 8192,
            threads: 0,
            compute: "auto".into(),
            max_change_lines: 400,
            max_prompt_tokens: 2500,
            pr_guard: true,
            commit_budget: 400,
            chat_budget_tokens: 700,
            chat_rag_tokens: 0,
        }
    }
}

impl LocalLlmConfig {
    /// The GGUF this config names under `models_dir` (the bundled
    /// embedder's `resolved_model_dir`): `path` when set, else
    /// `<models_dir>/llm/<model>/model.gguf`; `None` when neither is set.
    pub fn model_path(&self, models_dir: &std::path::Path) -> Option<PathBuf> {
        if !self.path.trim().is_empty() {
            return Some(expand_tilde(&self.path));
        }
        let m = self.model.trim();
        (!m.is_empty()).then(|| models_dir.join("llm").join(m).join("model.gguf"))
    }

    /// The GGUF a turn loads: [`Self::model_path`], except that the
    /// default `model` with no `path` goes through
    /// [`resolve_named_model`] (an earlier default while it is missing).
    pub fn resolve_model(&self, models_dir: &std::path::Path) -> Option<LocalModelPath> {
        if !self.path.trim().is_empty() {
            return Some(LocalModelPath {
                path: expand_tilde(&self.path),
                stands_in_for: None,
            });
        }
        let m = self.model.trim();
        (!m.is_empty()).then(|| resolve_named_model(models_dir, m))
    }

    /// `idle_unload_minutes` as a duration (`ZERO` = keep it resident).
    pub fn idle_unload(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.idle_unload_minutes.saturating_mul(60))
    }
}

/// Which embedder implementation to use. `ollama` (default) preserves
/// pre-profile behavior. `openai_compat` covers Azure APIM / OpenAI /
/// Voyage / vLLM. `bundled` runs in-process via ONNX, no network. `disabled`
/// returns an error from every `embed()` call — useful when the profile
/// wants vector search off entirely (e.g. air-gapped + no model fetched).
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EmbeddingBackend {
    #[default]
    Ollama,
    OpenaiCompat,
    Bundled,
    Disabled,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct EmbeddingsConfig {
    /// Backend selector. Defaults to `ollama` for back-compat.
    pub backend: EmbeddingBackend,
    /// Ollama base URL. Ignored by other backends.
    pub endpoint: String,
    /// Model id. Ollama tag (`nomic-embed-text`), OpenAI-compat model id /
    /// Azure deployment, or bundled model dir name (`bge-small-en-v1.5`).
    pub model: String,
    pub timeout_ms: u64,
    pub top_k: usize,
    /// Minutes an in-process model may sit unused before it is dropped
    /// from memory (`bundled` only). `0` keeps it resident once loaded.
    pub idle_unload_minutes: u64,
    /// ONNX Runtime intra-op threads for the `bundled` model. `0` lets
    /// ONNX Runtime use one per core.
    pub threads: usize,
    /// OpenAI-compat backend specifics. Ignored unless `backend = "openai_compat"`.
    pub openai_compat: OpenAiCompatEmbedConfig,
    /// Bundled ONNX backend specifics. Ignored unless `backend = "bundled"`.
    pub bundled: BundledEmbedConfig,
    /// Per-embedder network overrides. Merged onto the top-level
    /// `[network]` block at runtime.
    pub network: NetworkConfig,
}

/// OpenAI-compatible HTTP embedder. Covers vanilla OpenAI, Azure OpenAI
/// (via APIM), Voyage, vLLM, and anything else that speaks
/// `POST /embeddings` with `{ "input": ..., "model": ... }`. Its `Debug`
/// never prints `api_key`.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenAiCompatEmbedConfig {
    /// Base URL of the embeddings endpoint. Examples:
    ///   - OpenAI: `https://api.openai.com/v1`
    ///   - Azure APIM: `https://apim.corp.example.com/openai`
    ///   - Voyage: `https://api.voyageai.com/v1`
    pub endpoint: String,
    /// `bearer` (default — `Authorization: Bearer <key>`) or `api_key`
    /// (`api-key: <key>`, Azure-style).
    pub auth_header: String,
    /// Env var holding the key. Preferred over `api_key` for committed configs.
    pub api_key_env: String,
    /// Literal key — fallback when `api_key_env` is unset/empty. Avoid checking in.
    pub api_key: String,
    /// For Azure: appended as `?api-version=<value>` on the request URL.
    /// Empty disables.
    pub api_version: String,
    /// For Azure: deployment name. When set, URL becomes
    /// `<endpoint>/deployments/<deployment>/embeddings`. Empty falls back
    /// to `<endpoint>/embeddings` (OpenAI / Voyage style).
    pub deployment: String,
}

impl std::fmt::Debug for OpenAiCompatEmbedConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let key = if self.api_key.is_empty() {
            "<empty>"
        } else {
            "<set, not shown>"
        };
        f.debug_struct("OpenAiCompatEmbedConfig")
            .field("endpoint", &url_for_debug(&self.endpoint))
            .field("auth_header", &self.auth_header)
            .field("api_key_env", &self.api_key_env)
            .field("api_key", &key)
            .field("api_version", &self.api_version)
            .field("deployment", &self.deployment)
            .finish()
    }
}

/// In-process ONNX embedder. Files live under `model_dir/<model>/` and are
/// loaded via fastembed's user-defined-model path so we never reach out to
/// HuggingFace at runtime. Nothing downloads by itself: `kludge
/// fetch-models` (or `kludge init` when you accept the fetch) fetches the
/// release asset, checked against `release_sha256` before it is unpacked;
/// air-gapped users drop the files in by hand.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct BundledEmbedConfig {
    /// Root directory holding model subdirs. Tilde-expanded. Empty defaults
    /// to `$KLUDGE_MODELS_DIR` or the data dir's `models/`
    /// (`~/.klugutils/data/kludge/models`, before the move `~/.kludge/models`).
    /// `kludge-core`'s `data_move` rewrites a path under the other data dir
    /// when the folder moves.
    pub model_dir: String,
    /// SHA-256 of `model.onnx` for integrity checking. Empty = skip check.
    pub sha256: String,
    /// Read by nothing (kept so older documents load): no download ever
    /// starts by itself - `kludge fetch-models` is the only one.
    pub auto_fetch: bool,
    /// GitHub repo holding the model release asset.
    pub release_repo: String,
    /// Release tag carrying the asset. Pin per kludge release.
    pub release_tag: String,
    /// Release asset filename — a tar/tgz that extracts into
    /// `<model_dir>/<model>/`.
    pub release_asset: String,
    /// SHA-256 of the release asset (the tarball), checked by `kludge
    /// fetch-models` before anything is unpacked; empty refuses the fetch.
    /// Defaults to the published `models-v1` asset's ([`BUNDLED_ASSET_SHA256`]).
    pub release_sha256: String,
}

/// `[router.embeddings.bundled] release_sha256`'s default: the published
/// `models-v1` `kludge-models-bge-small-en-v1.5.tar.gz`.
pub const BUNDLED_ASSET_SHA256: &str =
    "4a43a84dd13d3a374aec2de5d9bca3dde6a169888670671b27851ce29cbb5974";

/// One `[[agents]]` entry. Its `Debug` names `env`'s keys only (an
/// agent's env often holds an API key) and hides an endpoint's userinfo.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentConfig {
    pub name: String,
    pub kind: String,
    pub command: Vec<String>,
    pub roles: Vec<String>,
    pub weight: f32,
    pub shim: Option<String>,
    pub env: BTreeMap<String, String>,
    /// Free-form description used by the embeddings router to score
    /// prompt-vs-agent fit. Falls back to `roles` when empty.
    pub description: String,
    /// Per-turn timeout in milliseconds. 0 disables. On expiry the chat
    /// re-routes the prompt to `router.fallback`.
    #[serde(default)]
    pub timeout_ms: u64,
    /// Optional system prompt prepended to every user turn before send.
    #[serde(default)]
    pub system_prompt: Option<String>,
    /// HTTP endpoint for `kind = "ollama"`. Ignored otherwise. Defaults
    /// to `http://localhost:11434` when missing.
    #[serde(default)]
    pub endpoint: Option<String>,
    /// Model tag for `kind = "ollama"` (e.g. `llama3.1:8b`); required
    /// there. For `kind = "local"`: a model directory name under
    /// `<models>/llm/` or a `.gguf` path, overriding `[router.local]`.
    #[serde(default)]
    pub model: Option<String>,
    /// Catalog of models the agent can serve. When empty, the agent
    /// uses `default_model` / `model` literally — no aliases, no
    /// multipliers, no policy gating. When non-empty, chat overrides
    /// like `!agent mini` resolve through `id` + `aliases`.
    #[serde(default)]
    pub models: Vec<ModelEntry>,
    /// Model id (must match a `models[].id`) used when the user picks
    /// the agent without naming a model. Falls back to `model` for
    /// back-compat when unset.
    #[serde(default)]
    pub default_model: Option<String>,
    /// Model id (must match a `models[].id`) used when the default
    /// model is unavailable or its multiplier exceeds policy. Empty
    /// = no fallback (errors out instead).
    #[serde(default)]
    pub fallback_model: Option<String>,
    /// Per-agent policy: cost caps + budget knobs. Top-level
    /// `[policy.roles]` table still wins for role-tagged routes.
    #[serde(default)]
    pub policy: AgentPolicy,
    /// How a `help`-role agent takes the key reference: `"full"` (the
    /// whole reference in its system prompt), `"retrieved"` (a short
    /// fixed system prompt plus a few retrieved excerpts per turn) or
    /// `"search"` (no model: a help question is answered by the key
    /// search, `kludge keys`). Unset: `search` for `kind = "local"`,
    /// `full` for every other kind ([`AgentConfig::help_mode`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
    /// `kind = "local"`: a help turn whose reply is the fixed "excerpts
    /// don't cover that" refusal is asked once more over only the best
    /// `second_look` sections of its excerpts (0 = off). Ignored by other
    /// kinds.
    pub second_look: usize,
    /// `kind = "local"`: keep the second look's answer only when every
    /// backticked key in it is in those sections or the system prompt;
    /// else the refusal stands.
    pub second_look_guard: bool,
    /// `kind = "local"`: how the second look asks ([`SecondLookMode`]).
    pub second_look_mode: SecondLookMode,
}

impl std::fmt::Debug for AgentConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentConfig")
            .field("name", &self.name)
            .field("kind", &self.kind)
            .field("command", &self.command)
            .field("roles", &self.roles)
            .field("weight", &self.weight)
            .field("shim", &self.shim)
            .field("env", &KeysOnly(&self.env))
            .field("description", &self.description)
            .field("timeout_ms", &self.timeout_ms)
            .field("system_prompt", &self.system_prompt)
            .field("endpoint", &self.endpoint.as_deref().map(url_for_debug))
            .field("model", &self.model)
            .field("models", &self.models)
            .field("default_model", &self.default_model)
            .field("fallback_model", &self.fallback_model)
            .field("policy", &self.policy)
            .field("help", &self.help)
            .field("second_look", &self.second_look)
            .field("second_look_guard", &self.second_look_guard)
            .field("second_look_mode", &self.second_look_mode)
            .finish()
    }
}

/// How a local help turn's second look asks (`[[agents]]
/// second_look_mode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SecondLookMode {
    /// The best sections under an intro that still allows "the excerpts
    /// don't cover it".
    Ask,
    /// An intro that says the excerpts hold the answer (no way out).
    Insist,
    /// `insist`, and the refusal's first token may not begin the reply;
    /// the key guard is always on. The default (measured best: kludge
    /// chat 68% -> 80% 2s + 3s with 3 sections).
    #[default]
    Force,
}

/// [`AgentConfig::second_look`]'s default.
pub const SECOND_LOOK_SECTIONS: usize = 3;
/// [`AgentConfig::second_look_guard`]'s default.
pub const SECOND_LOOK_GUARD: bool = true;

/// How a `help`-role agent gets the key reference (`AgentConfig::help`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HelpMode {
    /// The whole reference prepended to the system prompt (6.0's way).
    Full,
    /// A compact fixed system prompt; excerpts retrieved per turn.
    Retrieved,
    /// No model for a help question: the key search's best entries are
    /// the answer (7.6; the default for `kind = "local"`).
    Search,
}

/// One model entry in `[[agents.models]]`. `multiplier` is the cost
/// unit (1.0 = standard premium request, 0.0 = free / included, >1 =
/// premium with surcharge). `tier` is a free-form label kept around
/// so the UI can show "free / standard / premium" badges without
/// inferring from a float.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelEntry {
    pub id: String,
    pub multiplier: f32,
    pub tier: String,
    pub aliases: Vec<String>,
    /// Ask the user for confirmation before each send. Set on the
    /// expensive models (e.g. opus at 10x) so accidental selection
    /// doesn't burn budget.
    pub confirm: bool,
}

impl Default for ModelEntry {
    fn default() -> Self {
        Self {
            id: String::new(),
            multiplier: 1.0,
            tier: "standard".into(),
            aliases: Vec::new(),
            confirm: false,
        }
    }
}

/// Per-agent policy. Zero / empty values mean "no constraint".
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentPolicy {
    /// Auto-routing refuses (or downgrades to `fallback_model`) any
    /// model whose multiplier exceeds this. 0.0 = no cap.
    pub max_multiplier: f32,
    /// When true, picks the lowest-multiplier model that can fill the
    /// role over the configured default.
    pub prefer_free: bool,
    /// Surface a "this will cost ~Nx" hint before sending when the
    /// chosen model's multiplier is at or above this value. 0.0 = always.
    pub warn_above: f32,
    /// Soft daily budget in multiplier units. 0 = no budget tracking.
    /// Crossing the threshold triggers a warning; doesn't refuse.
    pub daily_budget_units: f32,
}

impl AgentConfig {
    /// How this agent takes the key reference when it holds the `help`
    /// role: an explicit `help = "full" | "retrieved" | "search"` wins;
    /// unset, a `local` agent searches and every other kind gets it in
    /// full. An unknown value counts as unset.
    pub fn help_mode(&self) -> HelpMode {
        match self.help.as_deref().map(str::trim) {
            Some(h) if h.eq_ignore_ascii_case("full") => HelpMode::Full,
            Some(h) if h.eq_ignore_ascii_case("retrieved") => HelpMode::Retrieved,
            Some(h) if h.eq_ignore_ascii_case("search") => HelpMode::Search,
            _ if self.kind == "local" => HelpMode::Search,
            _ => HelpMode::Full,
        }
    }

    /// Resolve `key` (either a `models[].id` or one of its `aliases`)
    /// to the matching entry. Case-sensitive — model ids and aliases
    /// are stable identifiers, not display text.
    pub fn resolve_model(&self, key: &str) -> Option<&ModelEntry> {
        self.models
            .iter()
            .find(|m| m.id == key || m.aliases.iter().any(|a| a == key))
    }

    /// The model id the agent uses when the caller didn't name one.
    /// Falls through `default_model` → `model` → first entry in
    /// `models[]`. Returns None when none of those are set.
    pub fn effective_default_model(&self) -> Option<String> {
        if let Some(d) = self.default_model.as_ref().filter(|s| !s.is_empty()) {
            return Some(d.clone());
        }
        if let Some(m) = self.model.as_ref().filter(|s| !s.is_empty()) {
            return Some(m.clone());
        }
        self.models.first().map(|m| m.id.clone())
    }
}

impl Default for ChatConfig {
    fn default() -> Self {
        Self {
            default_routing: "auto".into(),
            attach_active_tab: true,
            max_tokens: 4096,
            plan_temperature: 0.2,
            broadcast_strategy: "first-good".into(),
            broadcast_threshold: 0.5,
            rag_top_k: 3,
            rag_recency_weight: 0.25,
            rag_recency_half_life_days: 14.0,
            rag_budget_tokens: 2000,
            design_budget_tokens: 4000,
            why_explain_budget_tokens: 2000,
            design_agent: String::new(),
            help_docs: Vec::new(),
        }
    }
}

impl Default for RouterConfig {
    fn default() -> Self {
        Self {
            mode: "rules".into(),
            fallback: "ollama".into(),
            embeddings: EmbeddingsConfig::default(),
            local: LocalLlmConfig::default(),
        }
    }
}

impl Default for EmbeddingsConfig {
    fn default() -> Self {
        Self {
            backend: EmbeddingBackend::Ollama,
            endpoint: "http://localhost:11434".into(),
            model: "nomic-embed-text".into(),
            timeout_ms: 1500,
            top_k: 1,
            idle_unload_minutes: 5,
            threads: 4,
            openai_compat: OpenAiCompatEmbedConfig::default(),
            bundled: BundledEmbedConfig::default(),
            network: NetworkConfig::default(),
        }
    }
}

impl Default for OpenAiCompatEmbedConfig {
    fn default() -> Self {
        Self {
            endpoint: String::new(),
            auth_header: "bearer".into(),
            api_key_env: String::new(),
            api_key: String::new(),
            api_version: String::new(),
            deployment: String::new(),
        }
    }
}

impl Default for BundledEmbedConfig {
    fn default() -> Self {
        Self {
            model_dir: String::new(),
            sha256: String::new(),
            auto_fetch: true,
            release_repo: "dhishumb/kludge".into(),
            // Point at the published `models-v1` release so
            // `kludge fetch-models` works against a fresh config
            // without forcing the user to pass `--tag`. Bump when a
            // new model bundle lands.
            release_tag: "models-v1".into(),
            release_asset: "kludge-models-bge-small-en-v1.5.tar.gz".into(),
            release_sha256: BUNDLED_ASSET_SHA256.into(),
        }
    }
}

impl BundledEmbedConfig {
    /// Resolve `model_dir` against `$KLUDGE_MODELS_DIR` → `models/` in
    /// the data dir (klug-paths: `~/.klugutils/data/kludge/models`).
    /// Tilde expansion handled here.
    pub fn resolved_model_dir(&self) -> PathBuf {
        if !self.model_dir.is_empty() {
            return expand_tilde(&self.model_dir);
        }
        if let Ok(env) = std::env::var("KLUDGE_MODELS_DIR") {
            return expand_tilde(&env);
        }
        match klug_paths::data_dir(klug_paths::Product::Kludge) {
            Some(dir) => dir.join("models"),
            None => expand_tilde("~/.kludge/models"),
        }
    }
}

impl ProfileConfig {
    /// The explicit overlay directory (tilde-expanded), or `None` when
    /// `dir` is empty and overlays come from the `profile:<name>`
    /// documents in the store.
    pub fn resolved_dir(&self) -> Option<PathBuf> {
        (!self.dir.trim().is_empty()).then(|| expand_tilde(&self.dir))
    }
}

fn expand_tilde(raw: &str) -> PathBuf {
    let p = raw.trim();
    if let Some(rest) = p.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(p)
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            kind: "echo".into(),
            command: Vec::new(),
            roles: Vec::new(),
            weight: 1.0,
            shim: None,
            env: BTreeMap::new(),
            description: String::new(),
            timeout_ms: 0,
            system_prompt: None,
            endpoint: None,
            model: None,
            models: Vec::new(),
            default_model: None,
            fallback_model: None,
            policy: AgentPolicy::default(),
            help: None,
            second_look: SECOND_LOOK_SECTIONS,
            second_look_guard: SECOND_LOOK_GUARD,
            second_look_mode: SecondLookMode::Force,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            profile: ProfileConfig::default(),
            network: NetworkConfig::default(),
            policy: PolicyConfig::default(),
            chat: ChatConfig::default(),
            router: RouterConfig::default(),
            agents: vec![AgentConfig {
                name: "echo".into(),
                kind: "echo".into(),
                roles: vec!["debug".into(), "fallback".into()],
                weight: 0.1,
                ..Default::default()
            }],
            routes: BTreeMap::new(),
            coder: CoderConfig::default(),
            git: GitConfig::default(),
            editor: EditorConfig::default(),
            explorer: ExplorerConfig::default(),
            files: FilesConfig::default(),
            search: SearchConfig::default(),
            ui: UiConfig::default(),
            lsp: LspConfig::default(),
            http: HttpConfig::default(),
            cloud: CloudConfig::default(),
            notes: NotesConfig::default(),
            profiles: ProfilesConfig::default(),
        }
    }
}

impl Default for CoderConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            auto_index: true,
            top_k: 6,
            step_top_k: 3,
            multihop_retrieval: true,
            plan_budget_tokens: 2500,
            step_budget_tokens: 1500,
            roles: CoderRoles::default(),
            index: CoderIndexConfig::default(),
            test: CoderTestConfig::default(),
            iteration: CoderIterationConfig::default(),
            ship: CoderShipConfig {
                llm_derive_timeout_ms: 8000,
                ..Default::default()
            },
        }
    }
}

/// What the code index never walks unless told to (8.3): lock files,
/// minified files / bundles / source maps, vendored code, Python
/// environments and caches, coverage, web build output, test snapshots,
/// IDE folders, `.terraform/`, `.gradle/` - plus the 7.x defaults of
/// `[coder.index] exclude`. Gitignore lines, compiled first, before
/// `[coder.index] exclude`, `[search] exclude` and the repo's
/// `.kludge/search-ignore`, so a `!pattern` in any of those re-includes
/// one (`!vendor/`, `!Cargo.lock`). Applied whatever `[coder.index]
/// exclude` holds: a config saved with the old list still gets them.
pub const INDEX_DEFAULT_EXCLUDES: &[&str] = &[
    // The 7.x `[coder.index] exclude` defaults.
    "target/",
    "node_modules/",
    ".git/",
    "dist/",
    "build/",
    ".kludge/",
    // Lock files.
    "*.lock",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "poetry.lock",
    "Pipfile.lock",
    "uv.lock",
    "Cargo.lock",
    "go.sum",
    "composer.lock",
    "Gemfile.lock",
    // Minified files, bundles, source maps.
    "*.min.js",
    "*.min.css",
    "*.bundle.js",
    "*.chunk.js",
    "*.map",
    // Vendored code.
    "vendor/",
    "third_party/",
    // Python environments and caches.
    ".venv/",
    "venv/",
    ".tox/",
    ".nox/",
    "__pycache__/",
    ".mypy_cache/",
    ".pytest_cache/",
    ".ruff_cache/",
    ".ipynb_checkpoints/",
    // Coverage.
    "coverage/",
    "htmlcov/",
    ".nyc_output/",
    // Web build output.
    ".next/",
    ".nuxt/",
    ".svelte-kit/",
    ".parcel-cache/",
    ".turbo/",
    // Test snapshots.
    "__snapshots__/",
    // IDE folders (the editor reads `.vscode/launch.json` itself).
    ".idea/",
    ".vscode/",
    // Tool state.
    ".terraform/",
    ".gradle/",
];

impl Default for CoderIndexConfig {
    fn default() -> Self {
        Self {
            chunk_lines: 80,
            chunk_overlap: 16,
            exclude: vec![
                "target/".into(),
                "node_modules/".into(),
                ".git/".into(),
                "dist/".into(),
                "build/".into(),
                ".kludge/".into(),
            ],
            respect_gitignore: true,
            max_file_bytes: 1_000_000,
            // 150 lines: a big repo's whole tree would eat an 8k-token
            // planner window on its own (0 = no cap).
            max_dir_map_lines: 150,
            // For !tree we still want a sensible default cap so we
            // don't carpet-bomb the transcript on a 50k-file repo.
            max_dir_map_chat_lines: 1000,
            roots: Vec::new(),
            watch_git: true,
        }
    }
}

impl Default for CoderTestConfig {
    fn default() -> Self {
        Self {
            command: Vec::new(),
            timeout_ms: 120_000,
        }
    }
}

impl Default for CoderIterationConfig {
    fn default() -> Self {
        Self {
            max_steps_total: 12,
            max_retries_per_step: 3,
            fail_open: true,
        }
    }
}

/// The built-in `config` document: what loads while none is saved (and
/// used by `kludge init` as the base it mutates). Exposed
/// publicly so the init wizard can reuse the commented template
/// instead of inventing a parallel one.
pub const DEFAULT_TOML: &str = r##"# kludge config - every key kludge accepts, each with its default and a
# few words; a commented line shows a default (or an example) without
# setting it. docs/guides/config.md explains each table.
# Stored in kludge's database as the `config` document: edit it with
# `kludge config edit`, or `kludge config export` / `import`. Reload at
# runtime with !reload. A saved document is never rewritten for a new
# release: `kludge config export --defaults` prints this full list
# whatever you saved. Keys marked "accepted, currently no effect" parse
# (older documents still load) but nothing reads them today.

# Config overlay. When `active` is non-empty (or $KLUDGE_PROFILE is set)
# kludge deep-merges the `profile:<active>` document (the Settings tab
# shows it as overlay:<active>) on top of this base at load time - handy
# for per-machine swaps like "ollama at home, Azure gateway + bundled
# embedder at work". Env var wins over the value here. Not the same
# thing as [profiles] below (the KEY=value sets).
#
# [profile]
# active = "work"           # -> the profile:work document
# dir    = ""               # set to read <dir>/<name>.toml files instead

# HTTP plumbing (proxy, extra CA roots, timeout, headers) for the calls
# kludge's CLI makes: `kludge fetch-models` (downloads, with
# [router.embeddings.network] on top), `kludge models` (model discovery)
# and `kludge slm`'s embedder. The server's embedder reads only
# [router.embeddings.network]; the agents read neither, and there is no
# per-agent [network] table. Empty fields fall back to env vars
# (HTTPS_PROXY / HTTP_PROXY, SSL_CERT_FILE). Header values may
# interpolate `${VAR}` against the process env. Defaults: all empty, 0.
#
# [network]
# proxy      = "http://proxy.corp:8080"      # "" = HTTPS_PROXY / HTTP_PROXY
# ca_bundle  = "/etc/ssl/certs/corp-ca.pem"  # "" = SSL_CERT_FILE / system roots
# timeout_ms = 30000                         # per request; 0 = the backend's own
# extra_headers = { "X-User-Email" = "${USER_EMAIL}" }  # added to every request

# Role bindings - accepted, currently no effect: nothing routes by them
# yet (the Git tab and the router pick agents by their `roles` lists).
# Each would pin the agent (an [[agents]] name), the model on it (empty =
# the agent's own) and an optional confirm for one role tag.
#
# [policy.roles.review]
# agent   = "claude"
# model   = "opus"
# confirm = true

[chat]
default_routing  = "auto"     # "auto" | "broadcast" | "<agent name>"
# Attach the tab in front's context (its `chat_context`) to every turn.
attach_active_tab = true
# Accepted, currently no effect (nothing reads them):
# max_tokens       = 4096
# plan_temperature = 0.2
# broadcast picks a winner from N parallel responses:
#   "first-good" - accept first plan whose confidence >= broadcast_threshold
#   "vote"       - wait for all, score them, pick highest
#   "none"       - show every response side by side (no merge)
broadcast_strategy = "first-good"
broadcast_threshold = 0.5
# Code from the index attached to a `help` agent's turn (ollama): the
# best `rag_top_k` chunks, cut off before the one that would pass
# `rag_budget_tokens` (estimated as chars / 3.5, 0 = no cap). 3 and 2000
# leave room for the question and the answer in an 8k-token window.
rag_top_k         = 3
rag_budget_tokens = 2000
# Recency blended into the chunks' order: score = (1 - w) * relevance +
# w * recency, w = `rag_recency_weight` (0..1; 0 = relevance only); a
# file's recency halves every `rag_recency_half_life_days` since it
# changed (0 = no recency boost).
rag_recency_weight         = 0.25
rag_recency_half_life_days = 14.0
# `!design <question>` packs the code graph around the question (decision
# notes, definitions, repo layouts, code) cheapest-first to
# `design_budget_tokens`, shows the counts and sends on `y`;
# `design_agent` names who answers (empty = routed like any turn).
# `!why <symbol> --explain` packs its card, the linked decisions and the
# code to `why_explain_budget_tokens`. 0 = no cap.
design_budget_tokens      = 4000
why_explain_budget_tokens = 2000
design_agent              = ""
# Other tools the local help chat (a `help = "retrieved"` agent) answers
# for, from their own markdown docs on disk: one table per tool. `docs`
# are files, or directories whose *.md files are taken (one level;
# CHANGELOG*, CLAUDE.md and dot-files skipped); absolute or ~/ paths only.
# `name` is lowercase, unique and not "kludge"; `about` is one line for
# the system prompt. Re-read when a file changes; `kludge server status`
# counts them. Name the tools in the local agent's `description` too.
#
# [[chat.help_docs]]
# name  = "plyterm"
# about = "a terminal emulator: panes, tabs, a which-key sheet"
# docs  = ["~/source/rust/plyterm/README.md", "~/source/rust/plyterm/docs"]

[router]
mode     = "rules"            # "rules" | "embeddings"  (llm: tbd)
fallback = "ollama"           # local 8B catches anything the rules miss

# Used only when router.mode = "embeddings". Calls the configured
# embedder to embed the prompt + each agent's description; picks top_k
# by cosine similarity. Falls back to rules on any error or timeout.
#
# `backend` picks the embedder implementation:
#   "ollama"        (default) - POST to ollama's /api/embeddings.
#   "openai_compat" - POST to an OpenAI-style /embeddings endpoint
#                     (Azure APIM / OpenAI / Voyage / vLLM). Configure
#                     [router.embeddings.openai_compat] below.
#   "bundled"       - In-process ONNX via fastembed. Needs the model
#                     files under <model_dir>/<model>/ (default
#                     ~/.klugutils/data/kludge/models; run
#                     `kludge fetch-models` to download them). Compile
#                     with --features bundled-embeddings (default-on).
#   "disabled"      - Vector search off. Embed calls return an error;
#                     callers degrade silently.
[router.embeddings]
backend    = "ollama"
endpoint   = "http://localhost:11434"
model      = "nomic-embed-text"
timeout_ms = 1500
top_k      = 1
# The bundled model is loaded on first use (a semantic search, `!index`,
# embeddings routing), never at startup, and dropped again after
# `idle_unload_minutes` without an embed call (0 = keep it resident).
# `threads` caps ONNX Runtime's intra-op pool (0 = one per core).
# Both are ignored by the HTTP backends, which hold no model.
idle_unload_minutes = 5
threads             = 4

# The embedder's own HTTP plumbing (the ollama and openai_compat
# backends, and `kludge fetch-models`' download), laid over the top-level
# [network]: a non-empty field here wins, headers are merged. Same keys,
# same defaults (empty, 0).
#
# [router.embeddings.network]
# proxy         = ""
# ca_bundle     = ""
# timeout_ms    = 0
# extra_headers = {}

# OpenAI-compatible embedder. Used when backend = "openai_compat".
# Works for Azure APIM (set deployment + api_version), OpenAI, Voyage,
# and self-hosted vLLM. Auth: pick api_key_env (preferred) or api_key.
# Defaults: every field empty except auth_header = "bearer".
#
# [router.embeddings.openai_compat]
# endpoint    = "https://apim.corp.example.com/openai"
# auth_header = "api_key"            # "bearer" (default) or "api_key" (Azure)
# api_key_env = "AZURE_GW_KEY"       # the env var holding the key
# api_key     = ""                   # a literal key, used when api_key_env is unset; keep it out of shared configs
# api_version = "2024-10-21"         # Azure only: ?api-version=
# deployment  = "text-embedding-3-small-prod"  # Azure: <endpoint>/deployments/<this>/embeddings

# Bundled-ONNX embedder. Used when backend = "bundled". The model files
# live under <model_dir>/<model>/ - set `model` above to the dir name
# (e.g. "bge-small-en-v1.5"). `kludge fetch-models` downloads the
# tarball from a tagged GitHub Release (checked against release_sha256
# before it is unpacked); nothing downloads by itself. Air-gapped users
# drop the files in manually.
#
# [router.embeddings.bundled]
# model_dir     = ""                   # "" = $KLUDGE_MODELS_DIR, else ~/.klugutils/data/kludge/models
# sha256        = ""                   # optional: model.onnx's, checked on load
# auto_fetch    = true                 # accepted, currently no effect: nothing downloads by itself
# release_repo  = "dhishumb/kludge"
# release_tag   = "models-v1"          # pin per release
# release_asset = "kludge-models-bge-small-en-v1.5.tar.gz"
# release_sha256 = "4a43a84dd13d3a374aec2de5d9bca3dde6a169888670671b27851ce29cbb5974"

# In-process LLM for agents of `kind = "local"` (feature bundled-llm,
# default-on). Nothing loads until the first local turn, and the model is
# dropped again after `idle_unload_minutes` without one (0 = keep it).
# `kludge fetch-models --llm` downloads it into
# <models>/llm/<model>/model.gguf (<models>: [router.embeddings.bundled]
# model_dir, by default ~/.klugutils/data/kludge/models); `path` names a
# GGUF directly
# instead. With no file there (or both empty) a local agent answers
# "local: no model (kludge fetch-models --llm)" and the next holder of
# the role drafts. The defaults name the trained model of the models-v3
# release; while it is not installed, an installed llama3.2-3b-v2 (the
# previous default) answers instead. Its repo is private, so the plain
# download gets a 404 without access: fetch the asset yourself (`gh
# release download models-v3 -R dhishumb/kludge -p
# 'llama3.2-3b-v3.tar.gz'`, or the release page) and run `kludge
# fetch-models --llm --from llama3.2-3b-v3.tar.gz`.
# Size routing (the Git tab's commit / PR drafts): the `commit` /
# `pr_comment` holders are tried in config order, and a local holder is
# passed over for the next one (the frontier) when the change - secret
# files withheld, identical hunks across files counted once, lockfiles,
# generated and binary files left out - has more than `max_change_lines`
# changed lines (0 = no limit); the status line says so (`pr: copilot (412
# lines > 400 local)`). `pr_guard` keeps a local PR description or review
# draft that names a file or identifier the diff and its --stat lack off
# the screen: the next holder drafts it once more (none: the local draft
# with a warning). `commit_budget` caps the diff lines of the local
# agent's commit prompt (Copilot's keeps 800).
# Chat (7.6): a help question to a `help`-role local agent is answered by
# the key search (`kludge keys`) - the best keybindings and commands, no
# model call, no model needed. `help = "retrieved"` instead answers with
# the model from a short fixed system prompt plus excerpts of the key
# reference and the guides retrieved per turn, at most
# `chat_budget_tokens` (characters / 3.5); a turn whose message would
# pass `max_prompt_tokens` goes to `[router] fallback` with the reason.
# `chat_rag_tokens` adds code RAG to a local turn (0 = none).
# An agent's `help = "full" | "retrieved" | "search"` overrides the
# default (`search` for `kind = "local"`, `full` for every other kind).
# A local agent's `second_look = 3` (the default; 0 = off) asks a help
# turn that answered "The excerpts I have don't cover that" once more over
# only the best 3 sections of its excerpts; `second_look_guard = true`
# keeps that answer only when every backticked key in it is in those
# sections or the system prompt, else the refusal stands.
# `second_look_mode = "force"` (the default) tells it the excerpts hold
# the answer and bans the refusal's first token (always guarded);
# "insist" only tells it; "ask" still lets it say they don't cover it.
# See docs/guides/local-model.md.
[router.local]
model               = "llama3.2-3b-v3"
path                = ""
release_repo        = "dhishumb/kludge"
release_tag         = "models-v3"
release_asset       = ["llama3.2-3b-v3.tar.gz"]  # the release's file(s), in order
sha256              = "ca7e038105cdcb7dc47c00a737ef7ee14c6b13e18a407a7c55f4b5a7be47240c"  # of the whole asset, parts joined
idle_unload_minutes = 15
max_tokens          = 512
ctx                 = 8192
threads             = 0         # 0 = one per core (the CPU path)
compute             = "auto"    # "auto" (Metal, else the CPU) | "cpu" | "metal"
max_change_lines    = 400
max_prompt_tokens   = 2500
pr_guard            = true
commit_budget       = 400
chat_budget_tokens  = 700
chat_rag_tokens     = 0

# Local Ollama 8B - general-purpose chat + answers kludge usage questions.
# `roles = [..., "help", ...]` opts this agent into the auto-generated
# kludge-help system prompt (current keymap + tab descriptions are
# stitched in at startup). The `"commit"` role makes this the default
# drafter for the Git tab's `c` (commit message) flow - move that role
# to another agent in `[[agents]]` if you'd rather claude / aider write
# commits.
[[agents]]
name        = "ollama"
kind        = "ollama"
endpoint    = "http://localhost:11434"
model       = "llama3.1:8b"
roles       = ["chat", "help", "explain", "commit", "pr_comment", "fallback"]
weight      = 1.0
description = "Local Ollama 8B model - general questions, kludge usage help, quick explanations."

# Anthropic Claude over the ACP shim. Heavyweight; preferred for
# planning, design review, and long-context analysis.
[[agents]]
name        = "claude"
kind        = "acp"
command     = ["claude-code-acp"]
roles       = ["plan", "review", "explain", "long-context", "edit"]
weight      = 1.0
description = "Anthropic Claude Code via ACP - planning, code review, long-context reasoning."

# GitHub Copilot over the ACP shim. Best for short snippets and
# completion-style edits.
[[agents]]
name        = "copilot"
kind        = "acp"
command     = ["gh-copilot-acp"]
roles       = ["snippet", "completion", "edit"]
weight      = 0.8
description = "GitHub Copilot via ACP - snippets, completions, fast edits."

# In-process echo agent - kept for debug; never routed to by default.
[[agents]]
name    = "echo"
kind    = "echo"
roles   = ["debug"]
weight  = 0.1

# Every key an [[agents]] entry takes, with its default (an example
# where there is none); only `name` is required. `[[agents.models]]` is
# a catalogue of models the agent serves (default: none - `model` is used
# as written): `!<agent> <id or alias> <prompt>` picks one, and a
# multiplier over `[agents.policy] max_multiplier` is refused. The block
# uncommented as a whole is a valid entry.
#
# [[agents]]
# name          = "example"          # unique; what !<name>, routes and roles name
# kind          = "echo"             # "acp" | "ollama" | "local" | "echo" (| "azure-oauth" in a build with it)
# command       = []                 # acp: the argv to spawn, e.g. ["claude-code-acp"]
# roles         = []                 # tags the rules / roles route by: "chat", "help", "commit", "pr_comment", ...
# weight        = 1.0                # higher first among agents holding the same role; scales the embeddings router's score
# description   = ""                 # what the embeddings router matches a prompt against, with the name and roles
# endpoint      = "http://localhost:11434"  # ollama only (unset = this)
# model         = "llama3.1:8b"      # ollama: the tag (required); local: a dir under <models>/llm/ or a .gguf path
# timeout_ms    = 0                  # per turn; on expiry the prompt goes to [router] fallback; 0 = none
# system_prompt = "Be brief."        # prepended to every turn (unset = none)
# env           = { RUST_LOG = "info" }  # extra env for the spawned child, as written (default {})
# help          = "full"             # a help-role agent's key reference: "full" | "retrieved" | "search"
#                                    # (unset: "search" for kind = "local", "full" for the rest)
# second_look       = 3              # local only: re-ask a refused help turn over the best N sections; 0 = off
# second_look_guard = true           # local only: keep that answer only if its keys are in those sections
# second_look_mode  = "force"        # local only: "force" | "insist" | "ask" (see [router.local] above)
# default_model  = "opus"            # accepted, currently no effect (`kludge models` prints it); unset = `model`
# fallback_model = "sonnet"          # accepted, currently no effect (`kludge models` prints it); unset = none
# shim           = "my-shim"         # accepted, currently no effect; unset = none
#
# [[agents.models]]
# id         = "opus"
# multiplier = 1.0                   # cost units: 0 = free, 1 = standard, >1 premium
# tier       = "standard"            # a label `kludge models` shows
# aliases    = []                    # other names !<agent> <alias> accepts
# confirm    = false                 # accepted, currently no effect (`kludge models` shows it)
#
# [agents.policy]
# max_multiplier     = 0.0           # refuse a picked model above this multiplier; 0 = no cap
# prefer_free        = false         # accepted, currently no effect
# warn_above         = 0.0           # accepted, currently no effect
# daily_budget_units = 0.0           # accepted, currently no effect

# Commit messages and PR comments on the local model, the frontier for
# large changes: list the `kind = "local"` agent FIRST on `commit` /
# `pr_comment` and the frontier SECOND. The Git tab tries the holders in
# config order and passes the local one over for a change past
# `[router.local] max_change_lines` (and, with `pr_guard`, a PR draft
# naming a file or identifier the diff lacks), so small and mid-size
# changes draft locally and large ones go to the frontier. (Take the two
# roles off "ollama" above when you do.)
#
# Two local agents: "local" on [router.local]'s model (llama3.2-3b-v3,
# the help / commit model) for commits, and "local-pr" on
# llama3.2-3b-v4 for PR descriptions and review comments - v4 drafts PRs
# better (96% of its drafts grounded in the diff vs v3's 91%), v3 stays
# the help and commit model. Install v4 with `kludge fetch-models --llm`
# once the agent is in the config, or by hand (the repo is private):
# `gh release download models-v4 -R dhishumb/kludge -p
# 'llama3.2-3b-v4.tar.gz'` then `kludge fetch-models --llm --from
# llama3.2-3b-v4.tar.gz`.
#
# [[agents]]
# name  = "local"
# kind  = "local"
# roles = ["commit"]
#
# [[agents]]
# name  = "local-pr"
# kind  = "local"
# model = "llama3.2-3b-v4"
# roles = ["pr_comment"]
#
# At home the frontier is a larger aalpaca model:
# [[agents]]
# name     = "aalpaca"
# kind     = "ollama"
# endpoint = "http://127.0.0.1:11435"
# model    = "<a larger model aalpaca serves>"
# roles    = ["commit", "pr_comment"]
#
# At work it is Copilot (add the roles to the "copilot" agent above):
# roles       = ["snippet", "completion", "edit", "commit", "pr_comment"]

# Uncomment as you install more ACP-backed agents.
#
# [[agents]]
# name    = "aider"
# kind    = "acp"
# command = ["aider", "--acp"]
# roles   = ["edit", "rust", "python", "multi-file"]
#
# [[agents]]
# name    = "opencode"
# kind    = "acp"
# command = ["opencode", "serve", "--acp"]
# roles   = ["edit", "node", "ts"]

# Routing rules - first match wins. A key is one or more `kind:value`
# conditions joined by commas, and all must hold: `contains:<words>` (in
# the prompt, any case), `tab:<tab>` (the tab in front), `ext:<ext>` (an
# attached file's extension), `role:<name>` (always holds). Any other
# kind never matches, so a key cannot carry a sort prefix like `00-`.
# Rules are tried in the keys' alphabetical order (`contains:` before
# `ext:` before `tab:`); to try a narrower rule first, start its key with
# the condition that sorts first (`ext:rs,tab:files` comes before
# `tab:files`; `tab:files,ext:rs` does not). The router silently drops
# agents you haven't configured yet, so a rule like ["aider", "claude",
# "ollama"] falls through to ollama until you add aider; a rule left with
# none is skipped. When no rule matches, the prompt's words pick an agent
# by role, else `[router] fallback` answers.
[routes]
# Code edit / refactor / fix -> aider (when configured) -> claude -> ollama.
"contains:fix"      = ["aider", "claude", "ollama"]
"contains:refactor" = ["aider", "claude", "ollama"]
"contains:patch"    = ["aider", "claude", "ollama"]
"contains:bug"      = ["aider", "claude", "ollama"]
# Explanation / planning / review -> claude -> ollama.
"contains:explain"  = ["claude", "ollama"]
"contains:why"      = ["claude", "ollama"]
"contains:review"   = ["claude", "ollama"]
"contains:plan"     = ["claude", "ollama"]
"contains:design"   = ["claude", "ollama"]
# Snippet / completion -> copilot -> ollama.
"contains:complete" = ["copilot", "ollama"]
"contains:snippet"  = ["copilot", "ollama"]
"contains:autocomplete" = ["copilot", "ollama"]
# kludge usage questions -> ollama (it has the keymap as system prompt).
"contains:how do"   = ["ollama"]
"contains:how to"   = ["ollama"]
"contains:help"     = ["ollama"]
"contains:keybind"  = ["ollama"]
"contains:shortcut" = ["ollama"]
"contains:kludge"   = ["ollama"]
# Tab-scoped fallbacks: editor + Rust files lean on the coding stack.
"tab:editor"        = ["claude", "aider", "ollama"]
"tab:files,ext:rs"  = ["claude", "aider", "ollama"]

# Coder layer - `!agent` decompose -> generate -> apply -> test -> review.
# See docs/guides/coder.md for the full walkthrough.
[coder]
# Accepted, currently no effect (`!agent` runs either way):
# enabled    = true
# Index a project (a folder with .git / .kludge / .hg / .svn) the first
# time the Editor opens a file in it; a file outside any project is never
# indexed. `!index` and `kludge kg index` work either way.
auto_index = true
# Chunks retrieved for the `!agent` planner (top_k) and per step
# (step_top_k): 6 and 3 keep the prompt inside an 8k-token window.
top_k      = 6
step_top_k = 3
# The planner's / each step's retrieved context (the code graph around
# the request: decisions, definitions, the repo's layout, code), packed
# cheapest-first to these estimated-token budgets (0 = no cap).
plan_budget_tokens = 2500
step_budget_tokens = 1500
# Accepted, currently no effect: every search is hybrid (vectors + full
# text + the symbols a query names), which covers what the second hop did.
# multihop_retrieval = true

[coder.roles]
# Each role falls back to the chat default if unset.
# planner  = "claude"   # decomposes utterances
# coder    = "aider"    # writes code
# reviewer = "claude"   # advisory pass

[coder.index]
chunk_lines       = 80
chunk_overlap     = 16
respect_gitignore = true
max_file_bytes    = 1000000
# Gitignore syntax, on top of .gitignore and the built-in list (lock
# files, *.min.js / *.map, vendor/, .venv/ and the Python caches,
# coverage/, .next/ and the web build dirs, __snapshots__/, .idea/,
# .vscode/, .terraform/, .gradle/, plus the ones below). A `!pattern`
# here, in [search] exclude or in a repo's .kludge/search-ignore
# re-includes one: exclude = ["!vendor/"].
exclude = ["target/", "node_modules/", ".git/", "dist/", "build/", ".kludge/"]
# Directory-tree lines in the `!agent` planner prompt (0 = no cap): a
# big repo's whole tree would fill an 8k-token window on its own.
max_dir_map_lines = 150
# Directory-tree lines `!tree` prints in the chat (0 = no cap).
max_dir_map_chat_lines = 1000
# Roots `!index --all` covers besides the ones already indexed:
# roots = ["~/src/api", "~/src/web"]
roots = []
# Re-index a root on the server when its branch moves (a checkout, a
# pull): .git/HEAD and the ref it names, polled every 30 s.
watch_git = true

[coder.test]
# Auto-detected from project markers when empty:
#   Cargo.toml      -> ["cargo", "check"]
#   package.json    -> ["npm", "test"]
#   pyproject.toml  -> ["pytest"]
#   go.mod          -> ["go", "test", "./..."]
command    = []
# Accepted, currently no effect (nothing times the test run out):
# timeout_ms = 120000

[coder.iteration]
max_steps_total      = 12    # cap on the plan's steps
max_retries_per_step = 3     # retries of a step whose tests fail
fail_open            = true  # go on past a step that used up its retries

# `!ship` and the Git tab's ship pipeline (its test / format / pre-commit
# steps). `test` / `format` / `pre_commit` replace the command kludge
# derives for that step (unset = derived from the repo; [] skips the
# format / pre-commit step, and for `test` is the same as unset);
# `draft_agent` drafts the commit message and PR text (unset = the chat's
# default agent).
#
# [coder.ship]
# test        = ["cargo", "test"]
# format      = ["cargo", "fmt"]
# pre_commit  = []
# draft_agent = "claude"
# mode                  = "fast"     # accepted, currently no effect
# llm_derive_profile    = false      # accepted, currently no effect
# llm_derive_timeout_ms = 8000       # accepted, currently no effect
# prompt_template       = ""         # accepted, currently no effect

# Git tab - lazygit-style browser. Each entry is either a repo itself
# (if it has a `.git`) or a container whose subtree is walked up to 4
# levels for `.git` directories. Tilde expands to $HOME. node_modules /
# target / build / hidden dirs are skipped during the scan.
[git]
# repos = ["~/source", "~/work", "~/projects/specific-repo"]
repos = []
# Custom commands: a plain key runs `command` (sh -c, in the repo) with
# {sha} / {branch} / {file} from the Log / Branches / Status cursors,
# from the panes those name (every list pane with none); output opens in
# a read-only viewer. `confirm = true` asks y/N first. A key that
# collides with a built-in is reported in the status line and skipped.
# [[git.commands]]
# key = "x"
# name = "show stat"
# command = "git show --stat {sha}"
# confirm = false

# Editor tab - vim-modal multi-buffer editor with recursive splits.
[editor]
# Pane navigation leader. `<leader> h/j/k/l` moves focus, `<leader> z`
# maximizes. "space" or any single character.
leader        = "space"
# "absolute" (default), "relative", "off".
line_numbers  = "absolute"
# Idle delay before a pending chord prefix (<leader>, <leader> d, ...)
# opens the which-key sheet over the bottom of the tab. 0 = open at once.
which_key_delay_ms = 300
# Reading aids. The background tints below (cursor line, trailing
# whitespace, rulers) are 256-colour indexes picked for a DARK
# terminal; on a light theme set the ones you don't want to false.
# Whitespace glyphs: "none" | "boundary" | "trailing" | "selection" | "all".
render_whitespace  = "boundary"
# Indent guides: a shaded column in leading whitespace, under the dots
# (a `│` where no dot is drawn).
indent_guides      = true
# Whitespace as `·` / `→` instead of ASCII `.` / `>`. Prettier, but those
# two are ambiguous-width: if your terminal gives them two cells the pane
# borders shift right on every indented row. Try it and see.
unicode_whitespace_glyphs = false
# "auto" (first indented line decides) or a column count.
indent_width       = "auto"
# Band the cursor's row in the focused pane.
cursor_line        = true
# Flag trailing whitespace with a dark-red background.
trailing_whitespace = true
# Colour ()[]{} by nesting depth; the pair under the cursor is bold.
bracket_pairs      = true
# Ruler columns to tint, e.g. [80, 100]. Empty = off.
rulers             = []
# Cells a tab occupies. Matches edtui's own default; VS Code users
# may prefer 4.
tab_width          = 2
# Wrap long lines instead of scrolling horizontally (`:set nowrap`).
wrap               = true
# `+` (closed) / `-` (open) fold markers left of the line numbers.
# Folding (za zo zc zR zM zj zk) works either way.
fold_gutter        = true
# Minutes a session may sit with no terminal attached before it drops
# its render caches (syntax spans, bracket tables, previews). They
# rebuild on the first frame after you reattach. 0 = never.
detached_shed_minutes = 5
# Indent new lines on Enter / o / O: copy the indent, one level more
# after { ( [ (or `:` in Python / YAML); Enter between {} makes three
# lines.
auto_indent        = true
# Close ( [ { " ' ` as you type them; type over the closer, Backspace
# removes an empty pair. ' is left alone after a letter and in Rust.
auto_pairs         = true
# LSP formatting after :w - true, false, or extensions: ["rs", "py"].
format_on_save     = false
# Inlay hints from the language server (`: Type`, `name:`), dim, after
# the line - never inside it. <leader> r h toggles.
inlay_hints        = true
# The line's first diagnostic, dim, after the line: "eol" | "off".
# <leader> r v toggles; <leader> r e (or gl) shows them all in full.
diagnostic_text    = "eol"
# Git signs in the gutter (+ added, ~ changed, _ deleted below) and the
# <leader> g keys: s stage / r reset / p preview hunk, b / B blame.
git_signs          = true
# Rows kept between the cursor and the pane's top / bottom edge.
scrolloff          = 4
# Trim trailing whitespace on :w (:set tt). .editorconfig wins.
trim_trailing      = false
# Files over this many KiB open plain: no syntax, LSP, hints, git signs
# or bracket colours (:set lsp turns them back on). 0 = never.
large_file_kb      = 2048
# Syntax colours: "dracula" | "github-dark" | "github-light" |
# "solarized-dark" | "solarized-light" | "gruvbox-dark" | a bat theme
# name | a path to a .tmTheme. The UI keeps the terminal's palette;
# :colorscheme <name> switches for the session.
theme              = "dracula"
# Apply .editorconfig files (indent style / size, tab width, line
# endings, final newline, trailing whitespace).
editorconfig       = true
# Wrapped lines continue at their own indent (:set nobri turns it off).
breakindent        = true
# Band the cursor's column (:set cuc).
cursor_column      = false
# gq (gqq, gqip, visual gq) reflows text to this width.
textwidth          = 80
# Rows the debug panel opens with (6 at least). = / - in a focused
# panel pane grow / shrink it by 2 for the session.
debug_panel_height = 14
# `2 notes`, dim, after a definition line that notes link to
# ([[repo:path#symbol]]); <leader> t n lists them, <leader> t d writes one.
note_links         = false


# Language servers (rust-analyzer, pyright, gopls, ...), one per
# (language, project root), started when a file needs one.
[lsp]
# Stop a server after this many minutes with no file of its open in any
# session; the next file you open starts it again. 0 = keep running.
idle_shutdown_minutes = 10

# HTTP tab.
[http]
# A collection imported as a link to a Bruno folder (`I` with link: y,
# or `kludge http import <dir> --link`) re-reads on `R`. true also
# watches the folder and re-reads it when its files change.
watch_linked = false
# The collections tree when the tab opens: "collapsed" (every collection
# and folder closed), "open", or "remember" (as you left it, per
# collection). zR / zM in the tree open / close everything.
tree_start = "collapsed"
# Each history entry (' in the tab) keeps its response body up to this
# many KB, so Enter there reloads the response and D diffs against it.
# 0 keeps none.
history_body_kb = 256

# The sidebar's [ ] providers checkbox: m on it lists the providers under
# `prefix` on the Valkey connection `valkey`; Enter on one fills the body
# of your one runprovider request (POST {{BASE}}/runprovider: the request
# whose URL ends in /runprovider) in place - from the provider's saved
# entry (s saves one, d deletes it), else a sample generated from its
# schema (`schema_field`). Off while valkey or prefix is empty.
[http.providers]
# A Valkey connection: a [manual] connection's alias, an [aws] cache by its
# cache name (the word before the host on its [aws] row in the Cloud tab),
# or a redis:// / rediss:// URL. "profile" is the profile's own
# VALKEY_URL / VALKEY_HOST, not the Cloud tab's current connection.
valkey = ""
# The key prefix the providers live under, e.g. "adaptv2:dev:".
prefix = ""
# The hash field (or `<prefix><name>:<field>` key) holding the sample body.
schema_field = "schema"
# The collection searched first for the runprovider request (then every
# other collection).
collection = "providers"
# The collection-level header the runprovider request inherits, sent as
# `security_context: {{security_context}}`; a header of the same name on
# the request overrides it (a provider's entry keeps its own).
header = "security_context"
# The shared security context: the value of {{security_context}} (the
# runprovider request's collection's variable, refreshed from here). A long JSON fits
# in a multi-line literal string - paste it between the quotes, in the
# Settings tab's raw mode or `kludge config edit`:
#   security_context = '''{"user": "...", "entitlements": [...]}'''
security_context = ""

# Cloud tab - Valkey / S3 / DynamoDB / Vault / Lambda, with the active profile's
# credentials (AWS_REGION + AWS_ACCESS_KEY_ID / AWS_SECRET_ACCESS_KEY, or
# CLOUD_LOGIN_CMD, a credential-process command; VALKEY_URL for Valkey;
# `kludge cloud check` tests a profile). Read-only unless `allow_writes`
# is true; every put / delete asks y/n even then.
[cloud]
allow_writes = false
# The Valkey view's `?` searches the values of at most this many of the
# listed keys (on a worker; Esc cancels).
value_search_max_keys = 2000
# The Lambda view's Logs section shows a function's last this many log
# lines (CloudWatch Logs; R in the section reads them again).
lambda_log_lines = 200
# `w` in the Valkey view's keys watches them: every this many seconds
# the SCAN runs again and the open value is read again (only while the
# view is in front). 0 turns the toggle off.
valkey_watch_secs = 5

# Notes tab.
[notes]
# A folder every note is also kept in as `<vault>/<category>/<slug>.md`
# (front matter: id, title, tags, category, updated), synced both ways:
# a save writes the file, an edit on disk updates the note (newer wins;
# both changed keeps both, the disk copy as `<title> (disk)`). A file
# deleted on disk trashes the note; a note deleted here moves the file
# to `<vault>/.trash/`. Empty = off (no watcher thread).
vault = ""
# Trashed notes older than this many days are purged when the tab
# starts. 0 = never.
trash_days = 30
# The category holding templates: `n` offers its notes ({{date}},
# {{time}}, {{title}} expand); its `daily` note seeds `<leader> d`.
templates = "templates"
# The category decision notes (the `decision` template, <leader> t d in
# the editor, `kludge notes add --template decision`) are filed under.
decisions_category = "decisions"

# Files tab - three-pane yazi-style explorer.
[explorer]
# Image preview protocol. `"auto"` queries the terminal at startup;
# falls back to halfblocks (colored unicode-block rendering, like
# yazi's chafa) when detection fails. Set explicitly to bypass the
# probe - useful inside multiplexers like Zellij/tmux that block
# capability queries even when the outer terminal supports a real
# graphics protocol:
#   "auto"       - detect at startup (default)
#   "kitty"      - kitty graphics protocol (Kitty, Ghostty, WezTerm)
#   "iterm2"     - iTerm2 inline images (iTerm2, WezTerm)
#   "sixel"      - sixel (xterm, foot, WezTerm, Konsole)
#   "halfblocks" - universal colored-block fallback
image_protocol = "auto"

# Files tab behaviour.
[files]
# dd / D move the entry (or the marked entries) to the OS trash: ~/.Trash
# on macOS (the `trash` command when it is on PATH), the XDG trash
# (~/.local/share/Trash) elsewhere. X deletes for good after you type
# `yes`. false: dd / D delete for good too (after the y / n confirm).
trash = true
# The listing's starting sort: "name", "modified", "size" or "extension".
# Directories always come first. s cycles, S reverses (shown in the title).
sort = "name"

# Workspace search modal (<leader> f | <leader> / | F3).
[search]
# Agent that answers Ask mode - one-shot, off the chat transcript.
# Must name an [[agents]] entry. Empty = the chat's default agent.
ask_agent = ""
# Paths the Files / Text modes and `!index` skip, on top of .gitignore.
# Gitignore syntax, relative to the root being searched: `target/` is any
# directory named target, `/build` only the root's, `!keep.lock`
# re-includes. A repo can add its own in .kludge/search-ignore.
# exclude = ["target/", "*.lock", "node_modules/"]
# Tokens the RAG / Ask modes pack the code graph's neighbourhood to (the
# chat's packer; = / - in the modal change it for that open). 0 = the
# [chat] rag_budget_tokens.
rag_budget_tokens = 0

# Shell-wide look.
[ui]
# Background painted under every popup / overlay (help, palette, pickers,
# search, git modals, ...). "none" (the default) keeps them on the
# terminal's own background, like everything else kludge draws. In a
# transparent terminal, where whatever is behind the window bleeds
# through a popup's text, set a hex colour "#rrggbb" (e.g. "#141620").
overlay_background = "none"
# The tab order (the digit keys, Tab cycling, the tab bar when shown).
# Names are case-insensitive:
# editor, git, http, cloud, notes, settings, files. Tabs left out follow
# in this default order; a tab missing from the build is skipped. The DB
# browser is a view inside Notes (H / L there). Applies to new sessions.
tabs = ["editor", "git", "http", "cloud", "notes", "settings", "files"]
# `q` asks first: a one-line confirm over the bottom of the tab, where `y`
# (or a second `q`) ends this session - quits in --standalone - and any
# other key stays without doing anything. false: `q` quits at once.
confirm_quit = true
# The old tab bar across the top. false (the default): no top bar - reach a
# tab with <leader> <leader> e / g / h / c / n / s / f (editor, git, http,
# cloud, notes, settings, files) or a digit; a status row at the very bottom
# shows profile:<name> and the tab in front. Applies on reload.
tab_bar = false
# External markdown viewer: `O` on a markdown file in Files, `O` on a note
# and `:preview!` in the Editor run `<viewer> <path>` in your terminal
# (words split on spaces, e.g. "mdx" or "glow -p"); kludge comes back when
# it exits. A viewer not on PATH falls back to the OS opener (open /
# xdg-open) and the status line says so. Empty: the OS opener only. A GUI
# app goes through the opener form, e.g. "open -a Typora" on macOS.
markdown_viewer = "mdx"
# Once a day the server runs `git ls-remote --tags` against the checkout
# you installed from (recorded by scripts/install.sh in
# ~/.klugutils/data/kludge/install.json) and, when a newer vX.Y.Z tag exists, shows the
# upgrade command on the status row until dismissed (palette: "Dismiss
# update notice"). No network: nothing is shown. `kludge --check-update`
# asks now. false: never asks.
update_check = true
# The remote to ask instead of the install checkout's origin (a URL or a
# path). Empty: the recorded checkout's origin.
update_remote = ""

# Profiles: named KEY=value sets in two parts - [http] (the HTTP tab's
# {{KEY}}: base URLs, tokens) and [env] (exported to what the session
# spawns: the inline terminal, chat !sh, debug launches, git, the coder
# loop's commands). Edit them in the Settings tab (Profiles), the HTTP
# tab's sidebar (Profiles) or `kludge profile import`. The active profile
# is per session (the tab bar shows profile:<name>); this is where a new
# session starts. `[env]` is the old name of this table (still read, with
# a warning). See docs/guides/profiles.md.
[profiles]
active = "local"

"##;

impl Config {
    /// `$KLUDGE_CONFIG_PATH`, when set: an explicit config *file* that
    /// wins over the store. For tests and isolated daemons only.
    pub fn override_path() -> Option<PathBuf> {
        std::env::var_os("KLUDGE_CONFIG_PATH")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
    }

    /// Parse one document's text (no profile overlay), with the same
    /// sanitizing the full load applies. `Err` is the deserializer's
    /// message; `Ok` carries non-fatal warnings. A profile overlay is a
    /// partial config, so it validates through this too.
    pub fn from_toml_str(text: &str) -> Result<(Self, Vec<String>), String> {
        let value: toml::Value = toml::from_str(text).map_err(|e| e.to_string())?;
        Self::from_value(value, Vec::new(), text)
    }

    /// The full load over already-fetched text: parse `base`, then (when
    /// a profile is selected via `$KLUDGE_PROFILE` or `[profile] active`)
    /// deep-merge its overlay before deserializing. The overlay text comes
    /// from `<[profile] dir>/<name>.toml` when `dir` is set explicitly,
    /// else from `profile_text(name)` (the `profile:<name>` document).
    /// Never fails: a broken base falls back to `Config::default()` with a
    /// warning; profile failures are warnings and the base still loads.
    pub fn load_from(
        base: &str,
        profile_text: &dyn Fn(&str) -> Result<Option<String>, String>,
    ) -> (Self, Option<String>) {
        match Self::merge_and_parse(base, profile_text) {
            Ok((cfg, warnings)) => (cfg, (!warnings.is_empty()).then(|| warnings.join("\n"))),
            Err(e) => (Self::default(), Some(format!("invalid config: {e}"))),
        }
    }

    fn merge_and_parse(
        base: &str,
        profile_text: &dyn Fn(&str) -> Result<Option<String>, String>,
    ) -> Result<(Self, Vec<String>), String> {
        let mut value: toml::Value = toml::from_str(base).map_err(|e| e.to_string())?;
        let mut warnings: Vec<String> = Vec::new();

        // Profile selection: env var wins over [profile] active. Empty
        // strings are treated as unset.
        let env_profile = std::env::var("KLUDGE_PROFILE")
            .ok()
            .filter(|s| !s.is_empty());
        let cfg_profile_active = value
            .get("profile")
            .and_then(|p| p.get("active"))
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .filter(|s| !s.is_empty());
        let cfg_profile_dir = value
            .get("profile")
            .and_then(|p| p.get("dir"))
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .unwrap_or_default();

        if let Some(name) = env_profile.or(cfg_profile_active) {
            let (label, text) = if cfg_profile_dir.is_empty() {
                (format!("overlay:{name}"), profile_text(&name))
            } else {
                let path = expand_tilde(&cfg_profile_dir).join(format!("{name}.toml"));
                let text = fs::read_to_string(&path)
                    .map(Some)
                    .map_err(|e| e.to_string());
                (path.display().to_string(), text)
            };
            match text {
                Ok(Some(text)) => match toml::from_str::<toml::Value>(&text) {
                    Ok(overlay) => merge_value(&mut value, overlay),
                    Err(e) => warnings.push(format!("config overlay {label} is invalid: {e}")),
                },
                Ok(None) => warnings.push(format!("config overlay `{name}` not found ({label})")),
                Err(e) => warnings.push(format!("config overlay {label} unreadable: {e}")),
            }
        }
        Self::from_value(value, warnings, base)
    }

    /// `text` is the document the value came from: a refused
    /// `[[chat.help_docs]]` names its line in it.
    fn from_value(
        mut value: toml::Value,
        mut warnings: Vec<String>,
        text: &str,
    ) -> Result<(Self, Vec<String>), String> {
        sanitize_which_key_delay(&mut value, &mut warnings);
        migrate_env_table(&mut value, &mut warnings);
        let cfg: Config = value
            .try_into()
            .map_err(|e: toml::de::Error| e.to_string())?;
        if let Err(e) = validate_help_docs(&cfg.chat.help_docs) {
            let at = match help_docs_line(text, &e) {
                Some(n) => format!("line {n}"),
                None => format!("table {}", e.index + 1),
            };
            return Err(format!("[[chat.help_docs]] {at}: {}", e.message));
        }
        warnings.extend(cfg.editor.warnings());
        warnings.extend(cfg.ui.warnings());
        Ok((cfg, warnings))
    }

    pub fn agent(&self, name: &str) -> Option<&AgentConfig> {
        self.agents.iter().find(|a| a.name == name)
    }

    /// First agent (in config order) whose `roles` list contains `role`.
    /// Used by features that delegate to a role-tagged agent — e.g. the
    /// Git tab asks for the agent with role `"commit"` to draft commit
    /// messages, falling back to whichever the user assigned the role
    /// to (defaults to ollama).
    pub fn agent_with_role(&self, role: &str) -> Option<&AgentConfig> {
        self.agents
            .iter()
            .find(|a| a.roles.iter().any(|r| r == role))
    }

    /// Every agent whose `roles` list contains `role`, in config order:
    /// the Git tab's drafts try each in turn before the ollama rescue.
    pub fn agents_with_role(&self, role: &str) -> Vec<&AgentConfig> {
        self.agents
            .iter()
            .filter(|a| a.roles.iter().any(|r| r == role))
            .collect()
    }

    /// The agent config Ask mode should use: `[search] ask_agent` when it
    /// names a configured agent, else [`Config::default_agent`].
    pub fn search_ask_agent(&self) -> Option<&AgentConfig> {
        let want = self.search.ask_agent.trim();
        if !want.is_empty() {
            return self.agent(want);
        }
        self.default_agent().and_then(|n| self.agent(&n))
    }

    /// The search modal's starting RAG budget: `[search]
    /// rag_budget_tokens`, else (`0`) `[chat] rag_budget_tokens`.
    pub fn search_rag_budget(&self) -> usize {
        match self.search.rag_budget_tokens {
            0 => self.chat.rag_budget_tokens,
            n => n,
        }
    }

    /// Return the name of the agent the chat should default to when no
    /// explicit `!route` override is set. Phase 1: pick the configured
    /// `default_routing` if it names an agent, otherwise fall back to the
    /// router's fallback, otherwise the first agent in the list.
    pub fn default_agent(&self) -> Option<String> {
        let preferred = self.chat.default_routing.as_str();
        if preferred != "auto" && preferred != "broadcast" && self.agent(preferred).is_some() {
            return Some(preferred.to_string());
        }
        if self.agent(&self.router.fallback).is_some() {
            return Some(self.router.fallback.clone());
        }
        self.agents.first().map(|a| a.name.clone())
    }
}

/// `[env]` is the pre-v3.11 name of `[profiles]`: read it as
/// `[profiles]` with a warning; when both are present `[profiles]` wins
/// (and the warning says `[env]` was ignored).
fn migrate_env_table(value: &mut toml::Value, warnings: &mut Vec<String>) {
    let Some(table) = value.as_table_mut() else {
        return;
    };
    let Some(env) = table.remove("env") else {
        return;
    };
    if table.contains_key("profiles") {
        warnings.push("[env] is deprecated and ignored: [profiles] is set".into());
    } else {
        warnings.push("[env] is deprecated: rename it to [profiles] (same keys)".into());
        table.insert("profiles".into(), env);
    }
}

/// `[editor] which_key_delay_ms` must be a non-negative integer. A
/// negative or non-integer value would abort the whole deserialize, so
/// drop the key (the `EditorConfig` default then applies) and warn.
fn sanitize_which_key_delay(value: &mut toml::Value, warnings: &mut Vec<String>) {
    let Some(editor) = value.get_mut("editor").and_then(|e| e.as_table_mut()) else {
        return;
    };
    let bad = match editor.get("which_key_delay_ms") {
        None => return,
        Some(toml::Value::Integer(n)) if *n >= 0 => return,
        Some(v) => v.to_string(),
    };
    editor.remove("which_key_delay_ms");
    warnings.push(format!(
        "[editor] which_key_delay_ms must be a non-negative integer (got {bad}); using {DEFAULT_WHICH_KEY_DELAY_MS}"
    ));
}

/// Deep-merge `overlay` into `base`. Tables merge key-wise; everything else
/// (scalars, arrays, datetimes) replaces wholesale. Array-merge semantics
/// are intentionally not supported — config arrays are usually whole-list
/// overrides and a smart merge would surprise as often as it helped.
fn merge_value(base: &mut toml::Value, overlay: toml::Value) {
    use toml::Value;
    match (base, overlay) {
        (Value::Table(b), Value::Table(o)) => {
            for (k, v) in o {
                if let Some(slot) = b.get_mut(&k) {
                    merge_value(slot, v);
                } else {
                    b.insert(k, v);
                }
            }
        }
        (slot, overlay) => *slot = overlay,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_profiles(_: &str) -> Result<Option<String>, String> {
        Ok(None)
    }

    /// The configs that can hold a credential (an embedder's API key, an
    /// agent's env, extra headers, a proxy or endpoint password) never
    /// show it in `Debug` (security baseline: no secret in a log line).
    #[test]
    fn debug_never_shows_a_key_header_env_value_or_url_password() {
        let net = NetworkConfig {
            proxy: "http://me:proxy-pass-fake@proxy.example:3128".into(),
            extra_headers: [("X-Api-Key".to_string(), "hdr-fake-0001".to_string())].into(),
            ..Default::default()
        };
        let emb = OpenAiCompatEmbedConfig {
            endpoint: "https://tok-fake-0002@api.example/v1".into(),
            api_key: "sk-fake-0003".into(),
            ..Default::default()
        };
        let agent = AgentConfig {
            env: [("OPENAI_API_KEY".to_string(), "sk-fake-0004".to_string())].into(),
            endpoint: Some("http://u:pw-fake-0005@localhost:11434".into()),
            ..Default::default()
        };
        let shown = format!("{net:?} {emb:?} {agent:?}");
        for secret in [
            "proxy-pass-fake",
            "hdr-fake-0001",
            "tok-fake-0002",
            "sk-fake-0003",
            "sk-fake-0004",
            "pw-fake-0005",
        ] {
            assert!(!shown.contains(secret), "{secret} leaked: {shown}");
        }
        for name in ["X-Api-Key", "OPENAI_API_KEY", "proxy.example", "api.example"] {
            assert!(shown.contains(name), "{name} missing: {shown}");
        }
        for ok in [
            "https://gw.example/openai",
            "http://localhost:8080/x",
            "http://127.0.0.1/x",
            "http://[::1]:9/x",
        ] {
            assert_eq!(token_over_plain_http(ok), None, "{ok}");
        }
        let why = token_over_plain_http("http://gw.example/openai").unwrap();
        assert!(why.contains("gw.example") && why.contains("https"), "{why}");
        assert!(token_over_plain_http("http://u:p@10.0.0.5:80").is_some());
        assert_eq!(url_for_debug("https://h/p?q=1"), "https://h/p?q=1");
        assert_eq!(url_for_debug("redis://u:p@h:1/0"), "redis://u:********@h:1/0");
        assert_eq!(url_for_debug("https://t@h/x@y"), "https://********@h/x@y");
    }

    /// `[ui] tabs`: the default order; a custom one (case-insensitive,
    /// `explorer` = `files`), the rest appended in default order;
    /// unknown names and `db` warned about and skipped.
    #[test]
    fn ui_tabs_order_and_warnings() {
        let cfg = Config::default();
        assert_eq!(cfg.ui.tab_order(), DEFAULT_TABS.to_vec());
        let (d, _) = Config::load_from(DEFAULT_TOML, &no_profiles);
        assert_eq!(d.ui.tab_order(), DEFAULT_TABS.to_vec());

        let base = "[ui]\ntabs = [\"Files\", \"GIT\", \"nope\", \"db\", \"git\", \"Explorer\"]\n";
        let (cfg, warn) = Config::load_from(base, &no_profiles);
        assert_eq!(
            cfg.ui.tab_order(),
            vec![
                "files", "git", "editor", "http", "cloud", "notes", "settings"
            ]
        );
        let warn = warn.unwrap();
        assert!(warn.contains("unknown tab \"nope\" ignored"), "{warn}");
        assert!(
            warn.contains("\"db\" is a view inside the Notes tab"),
            "{warn}"
        );

        let (cfg, warn) = Config::load_from("[ui]\ntabs = []\n", &no_profiles);
        assert_eq!(warn, None);
        assert_eq!(
            cfg.ui.tab_order(),
            DEFAULT_TABS.to_vec(),
            "empty: the default"
        );
    }

    /// Plan test 3 (config half): the built-in default text parses to the
    /// same config, warning-free.
    #[test]
    fn load_from_default_toml_is_clean() {
        let (cfg, warn) = Config::load_from(DEFAULT_TOML, &no_profiles);
        assert_eq!(warn, None);
        let (direct, _) = Config::from_toml_str(DEFAULT_TOML).unwrap();
        assert_eq!(
            toml::Value::try_from(&cfg).unwrap(),
            toml::Value::try_from(&direct).unwrap()
        );
        assert!(!cfg.agents.is_empty(), "DEFAULT_TOML ships agents");
    }

    #[test]
    fn from_toml_str_rejects_bad_types_and_load_from_falls_back() {
        let err = Config::from_toml_str("[editor]\ntab_width = \"x\"\n").unwrap_err();
        assert!(
            err.contains("tab_width") || err.contains("integer"),
            "{err}"
        );
        let (cfg, warn) = Config::load_from("[editor]\ntab_width = \"x\"\n", &no_profiles);
        assert!(warn.unwrap().starts_with("invalid config"));
        assert_eq!(cfg.editor.tab_width, Config::default().editor.tab_width);
    }

    /// Plan test 4: a `profile:work` overlay merges exactly as the file
    /// overlay did - tables key-wise, scalars replaced.
    #[test]
    fn profile_overlay_document_merges() {
        if std::env::var_os("KLUDGE_PROFILE").is_some() {
            return; // an ambient profile would win over [profile] active
        }
        let base = "[profile]\nactive = \"work\"\n\n[editor]\ntab_width = 8\nwrap = true\n\n[ui]\noverlay_background = \"#101010\"\n";
        let lookup = |name: &str| -> Result<Option<String>, String> {
            assert_eq!(name, "work");
            Ok(Some(
                "[editor]\ntab_width = 2\n\n[ui]\noverlay_background = \"none\"\n".into(),
            ))
        };
        let (cfg, warn) = Config::load_from(base, &lookup);
        assert_eq!(warn, None);
        assert_eq!(cfg.editor.tab_width, 2, "overlay scalar wins");
        assert!(
            cfg.editor.wrap,
            "base key the overlay doesn't name survives"
        );
        assert_eq!(cfg.ui.overlay_background, "none");

        let (cfg, warn) = Config::load_from(base, &no_profiles);
        assert!(warn.unwrap().contains("config overlay `work` not found"));
        assert_eq!(cfg.editor.tab_width, 8, "a missing overlay leaves the base");

        let broken = |_: &str| -> Result<Option<String>, String> { Ok(Some("[[[".into())) };
        let (cfg, warn) = Config::load_from(base, &broken);
        assert!(
            warn.unwrap()
                .contains("config overlay overlay:work is invalid")
        );
        assert_eq!(cfg.editor.tab_width, 8);
    }

    #[test]
    fn explicit_profile_dir_reads_files() {
        if std::env::var_os("KLUDGE_PROFILE").is_some() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("kludge-profile-dir-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("home.toml"), "[editor]\ntab_width = 3\n").unwrap();
        let base = format!(
            "[profile]\nactive = \"home\"\ndir = \"{}\"\n",
            dir.display()
        );
        let never =
            |_: &str| -> Result<Option<String>, String> { panic!("dir set: no store lookup") };
        let (cfg, warn) = Config::load_from(&base, &never);
        assert_eq!(warn, None);
        assert_eq!(cfg.editor.tab_width, 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_value_overlays_scalars_and_tables() {
        let mut base: toml::Value = toml::from_str(
            "[a]\nb = 1\nc = \"keep\"\n[d]\ne = true\n"
        ).unwrap();
        let overlay: toml::Value = toml::from_str(
            "[a]\nb = 99\n[d]\ne = false\nf = \"new\"\n"
        ).unwrap();
        merge_value(&mut base, overlay);
        let s = toml::to_string(&base).unwrap();
        assert!(s.contains("b = 99"), "scalar should be overridden: {s}");
        assert!(s.contains("c = \"keep\""), "untouched scalar should remain: {s}");
        assert!(s.contains("e = false"), "nested override should win: {s}");
        assert!(s.contains("f = \"new\""), "new nested key should be added: {s}");
    }

    #[test]
    fn which_key_delay_defaults_to_300() {
        assert_eq!(
            EditorConfig::default().which_key_delay_ms,
            DEFAULT_WHICH_KEY_DELAY_MS
        );
        let cfg: Config = toml::from_str("[editor]\nleader = \"space\"\n").unwrap();
        assert_eq!(cfg.editor.which_key_delay_ms, 300);
    }

    #[test]
    fn which_key_delay_accepts_zero() {
        let mut v: toml::Value =
            toml::from_str("[editor]\nwhich_key_delay_ms = 0\n").unwrap();
        let mut warnings = Vec::new();
        sanitize_which_key_delay(&mut v, &mut warnings);
        assert!(warnings.is_empty());
        let cfg: Config = v.try_into().unwrap();
        assert_eq!(cfg.editor.which_key_delay_ms, 0);
    }

    #[test]
    fn which_key_delay_rejects_negative_and_keeps_the_default() {
        let mut v: toml::Value =
            toml::from_str("[editor]\nwhich_key_delay_ms = -1\n").unwrap();
        let mut warnings = Vec::new();
        sanitize_which_key_delay(&mut v, &mut warnings);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("which_key_delay_ms"));
        let cfg: Config = v.try_into().unwrap();
        assert_eq!(cfg.editor.which_key_delay_ms, DEFAULT_WHICH_KEY_DELAY_MS);
    }

    #[test]
    fn which_key_delay_rejects_a_non_integer() {
        let mut v: toml::Value =
            toml::from_str("[editor]\nwhich_key_delay_ms = \"fast\"\n").unwrap();
        let mut warnings = Vec::new();
        sanitize_which_key_delay(&mut v, &mut warnings);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        let cfg: Config = v.try_into().unwrap();
        assert_eq!(cfg.editor.which_key_delay_ms, DEFAULT_WHICH_KEY_DELAY_MS);
    }

    #[test]
    fn git_commands_default_empty_and_parse() {
        let cfg: Config = toml::from_str(DEFAULT_TOML).expect("DEFAULT_TOML parses");
        assert!(cfg.git.commands.is_empty());
        // The commented example in DEFAULT_TOML, uncommented, parses.
        let example: String = DEFAULT_TOML
            .lines()
            .skip_while(|l| !l.starts_with("# [[git.commands]]"))
            .take(5)
            .map(|l| l.trim_start_matches("# ").to_string() + "\n")
            .collect();
        let cfg: Config = toml::from_str(&example).expect("example parses");
        assert_eq!(
            cfg.git.commands,
            [GitCommand {
                key: "x".into(),
                name: "show stat".into(),
                command: "git show --stat {sha}".into(),
                confirm: false,
            }]
        );
        let cfg: Config = toml::from_str(
            "[git]\ncommands = [{ key = \"e\", command = \"echo {file}\", confirm = true }]\n",
        )
        .unwrap();
        assert!(cfg.git.commands[0].confirm && cfg.git.commands[0].name.is_empty());
    }

    #[test]
    fn default_toml_parses_with_the_which_key_delay() {
        let cfg: Config = toml::from_str(DEFAULT_TOML).expect("DEFAULT_TOML parses");
        assert_eq!(cfg.editor.which_key_delay_ms, 300);
    }

    #[test]
    fn shed_and_lsp_idle_keys_default_parse_and_zero_means_never() {
        let cfg: Config = toml::from_str(DEFAULT_TOML).expect("DEFAULT_TOML parses");
        assert_eq!(cfg.editor.detached_shed_minutes, 5);
        assert_eq!(cfg.lsp.idle_shutdown_minutes, 10);
        let d = Config::default();
        assert_eq!(d.editor.detached_shed_minutes, 5);
        assert_eq!(d.lsp.idle_shutdown_minutes, 10);
        assert_eq!(
            d.editor.detached_shed(),
            Some(std::time::Duration::from_secs(300))
        );
        assert_eq!(
            d.lsp.idle_shutdown(),
            Some(std::time::Duration::from_secs(600))
        );
        let cfg: Config = toml::from_str(
            "[editor]\ndetached_shed_minutes = 0\n[lsp]\nidle_shutdown_minutes = 0\n",
        )
        .unwrap();
        assert_eq!(cfg.editor.detached_shed(), None);
        assert_eq!(cfg.lsp.idle_shutdown(), None);
    }

    #[test]
    fn ui_overlay_background_defaults_parses_and_opts_out() {
        let cfg: Config = toml::from_str(DEFAULT_TOML).expect("DEFAULT_TOML parses");
        assert_eq!(cfg.ui.overlay_background, "none");
        assert_eq!(cfg.ui.overlay_rgb(), None);
        assert_eq!(Config::default().ui.overlay_rgb(), None);
        let cfg: Config = toml::from_str("[ui]\noverlay_background = \"#141620\"").unwrap();
        assert_eq!(cfg.ui.overlay_rgb(), Some((0x14, 0x16, 0x20)));
        let cfg: Config = toml::from_str("[ui]\noverlay_background = \"\"").unwrap();
        assert_eq!(cfg.ui.overlay_rgb(), None);
        assert_eq!(parse_hex_rgb("ff0080"), Some((255, 0, 128)));
        assert_eq!(parse_hex_rgb("#12345"), None);
        assert_eq!(parse_hex_rgb("#gg0000"), None);
        assert_eq!(parse_hex_rgb(""), None);
    }

    #[test]
    fn ui_markdown_viewer_defaults_to_mdx_and_parses() {
        let cfg: Config = toml::from_str(DEFAULT_TOML).expect("DEFAULT_TOML parses");
        assert_eq!(cfg.ui.markdown_viewer, "mdx");
        assert_eq!(Config::default().ui.markdown_viewer, "mdx");
        let cfg: Config = toml::from_str("[ui]\nconfirm_quit = true").unwrap();
        assert_eq!(cfg.ui.markdown_viewer, "mdx");
        let cfg: Config = toml::from_str("[ui]\nmarkdown_viewer = \"glow -p\"").unwrap();
        assert_eq!(cfg.ui.markdown_viewer, "glow -p");
        // Explicitly empty: the OS opener only.
        let cfg: Config = toml::from_str("[ui]\nmarkdown_viewer = \"\"").unwrap();
        assert_eq!(cfg.ui.markdown_viewer, "");
    }

    #[test]
    fn ui_tab_bar_defaults_off_and_opts_in() {
        let cfg: Config = toml::from_str(DEFAULT_TOML).expect("DEFAULT_TOML parses");
        assert!(!cfg.ui.tab_bar);
        assert!(!Config::default().ui.tab_bar);
        let cfg: Config = toml::from_str("[ui]\nconfirm_quit = true").unwrap();
        assert!(!cfg.ui.tab_bar, "[ui] without the key: off");
        let cfg: Config = toml::from_str("[ui]\ntab_bar = true").unwrap();
        assert!(cfg.ui.tab_bar);
    }

    #[test]
    fn ui_confirm_quit_defaults_on_and_opts_out() {
        let cfg: Config = toml::from_str(DEFAULT_TOML).expect("DEFAULT_TOML parses");
        assert!(cfg.ui.confirm_quit);
        assert!(Config::default().ui.confirm_quit);
        let cfg: Config = toml::from_str("[ui]\ntabs = []").unwrap();
        assert!(cfg.ui.confirm_quit, "[ui] without the key: on");
        let cfg: Config = toml::from_str("[ui]\nconfirm_quit = false").unwrap();
        assert!(!cfg.ui.confirm_quit);
    }

    #[test]
    fn search_ask_agent_defaults_and_overrides() {
        let cfg: Config = toml::from_str(DEFAULT_TOML).expect("DEFAULT_TOML parses");
        assert_eq!(cfg.search.ask_agent, "");
        // Empty falls back to the chat's default agent.
        let mut cfg = Config::default();
        assert_eq!(cfg.search_ask_agent().map(|a| a.name.as_str()), Some("echo"));
        // A configured name wins; an unknown one resolves to nothing.
        cfg.search.ask_agent = "echo".into();
        assert_eq!(cfg.search_ask_agent().map(|a| a.name.as_str()), Some("echo"));
        cfg.search.ask_agent = "nope".into();
        assert!(cfg.search_ask_agent().is_none());
    }

    #[test]
    fn search_rag_budget_falls_back_to_the_chats() {
        let cfg: Config = toml::from_str(DEFAULT_TOML).expect("DEFAULT_TOML parses");
        assert_eq!(cfg.search.rag_budget_tokens, 0);
        assert_eq!(cfg.search_rag_budget(), cfg.chat.rag_budget_tokens);
        let cfg: Config =
            toml::from_str("[search]\nrag_budget_tokens = 3500\n[chat]\nrag_budget_tokens = 900\n")
                .unwrap();
        assert_eq!(cfg.search_rag_budget(), 3500);
        let cfg: Config = toml::from_str("[chat]\nrag_budget_tokens = 900\n").unwrap();
        assert_eq!(cfg.search_rag_budget(), 900);
    }

    #[test]
    fn search_exclude_is_empty_by_default_and_parses() {
        assert!(Config::default().search.exclude.is_empty());
        let shipped: Config = toml::from_str(DEFAULT_TOML).unwrap();
        assert!(
            shipped.search.exclude.is_empty(),
            "the example stays commented"
        );
        assert!(DEFAULT_TOML.contains("# exclude = [\"target/\", \"*.lock\", \"node_modules/\"]"));
        let cfg: Config =
            toml::from_str("[search]\nexclude = [\"target/\", \"*.lock\"]\n").unwrap();
        assert_eq!(cfg.search.exclude, vec!["target/", "*.lock"]);
    }

    #[test]
    fn http_tree_start_defaults_to_collapsed_and_parses() {
        assert_eq!(Config::default().http.tree_start, TreeStart::Collapsed);
        assert_eq!(Config::default().http.history_body_kb, 256);
        let shipped: Config = toml::from_str(DEFAULT_TOML).unwrap();
        assert_eq!(shipped.http.tree_start, TreeStart::Collapsed);
        assert_eq!(shipped.http.history_body_kb, 256);
        let cfg: Config = toml::from_str("[http]\nhistory_body_kb = 8\n").unwrap();
        assert_eq!(cfg.http.history_body_kb, 8);
        for (text, want) in [
            ("open", TreeStart::Open),
            ("remember", TreeStart::Remember),
            ("collapsed", TreeStart::Collapsed),
        ] {
            let cfg: Config = toml::from_str(&format!("[http]\ntree_start = \"{text}\"\n")).unwrap();
            assert_eq!(cfg.http.tree_start, want);
        }
        assert!(toml::from_str::<Config>("[http]\ntree_start = \"sideways\"\n").is_err());
    }

    #[test]
    fn http_providers_default_off_and_parse() {
        let d = ProvidersConfig::default();
        assert_eq!(Config::default().http.providers, d);
        let shipped: Config = toml::from_str(DEFAULT_TOML).unwrap();
        assert_eq!(shipped.http.providers, d, "DEFAULT_TOML = the struct");
        assert_eq!(d.missing(), vec!["valkey", "prefix"]);
        let set = ProvidersConfig {
            valkey: "dev".into(),
            prefix: "adaptv2:dev:".into(),
            ..d.clone()
        };
        assert!(
            set.missing().is_empty(),
            "valkey and prefix are all it needs"
        );
        assert_eq!(
            (d.schema_field.as_str(), d.collection.as_str()),
            ("schema", "providers")
        );
        assert_eq!(d.header, "security_context");
        // An older document without the table loads.
        let cfg: Config = toml::from_str("[http]\nhistory_body_kb = 8\n").unwrap();
        assert_eq!(cfg.http.providers, d);
        // A 5.8.x document with `url` still parses (the key is ignored).
        let cfg: Config = toml::from_str(
            "[http.providers]\nurl = \"{{BASE}}/runprovider\"\nvalkey = \"dev\"\nprefix = \"adaptv2:dev:\"\n",
        )
        .unwrap();
        let (old, _) = Config::from_toml_str(
            "[http.providers]\nurl = \"x\"\nvalkey = \"dev\"\nprefix = \"p:\"\n",
        )
        .expect("an old document with url loads");
        assert_eq!(
            (
                old.http.providers.valkey.as_str(),
                old.http.providers.prefix.as_str()
            ),
            ("dev", "p:")
        );
        let p = &cfg.http.providers;
        assert!(p.missing().is_empty());
        assert_eq!(p.prefix, "adaptv2:dev:");
        assert_eq!(p.schema_field, "schema", "the rest defaulted");
        assert_eq!(
            ProvidersConfig {
                prefix: " ".into(),
                ..p.clone()
            }
            .missing(),
            vec!["prefix"]
        );
    }

    #[test]
    fn merge_value_arrays_replace_wholesale() {
        let mut base: toml::Value = toml::from_str("xs = [1, 2, 3]").unwrap();
        let overlay: toml::Value = toml::from_str("xs = [9]").unwrap();
        merge_value(&mut base, overlay);
        assert_eq!(base.get("xs").unwrap().as_array().unwrap().len(), 1);
    }

    #[test]
    fn expand_env_resolves_and_passes_through() {
        unsafe { std::env::set_var("KLUDGE_TEST_VAR", "hello"); }
        assert_eq!(expand_env("v=${KLUDGE_TEST_VAR}!"), "v=hello!");
        assert_eq!(expand_env("plain"), "plain");
        assert_eq!(expand_env("$open${ENDS"), "$open${ENDS"); // unterminated → kept verbatim from $
        unsafe { std::env::remove_var("KLUDGE_TEST_VAR"); }
        assert_eq!(expand_env("${MISSING}x"), "x"); // missing → empty
    }

    #[test]
    fn network_overlay_replaces_non_empty_and_unions_headers() {
        let base = NetworkConfig {
            proxy: "http://proxy".into(),
            ca_bundle: "/etc/ssl/ca.pem".into(),
            timeout_ms: 1000,
            extra_headers: [("X-Base".to_string(), "v1".to_string())].into(),
        };
        let local = NetworkConfig {
            proxy: String::new(),
            ca_bundle: "/other.pem".into(),
            timeout_ms: 0,
            extra_headers: [("X-Local".to_string(), "v2".to_string())].into(),
        };
        let out = base.overlay(&local);
        assert_eq!(out.proxy, "http://proxy", "empty local proxy → keep base");
        assert_eq!(out.ca_bundle, "/other.pem", "non-empty local ca_bundle wins");
        assert_eq!(out.timeout_ms, 1000, "zero local timeout → keep base");
        assert!(out.extra_headers.contains_key("X-Base"));
        assert!(out.extra_headers.contains_key("X-Local"));
    }

    /// The retrieval defaults fit an 8k-token agent window (5.0), in the
    /// built-in config and in the `DEFAULT_TOML` text alike.
    #[test]
    fn retrieval_defaults_fit_an_8k_window() {
        let parsed: Config = toml::from_str(DEFAULT_TOML).expect("DEFAULT_TOML must parse");
        for (what, cfg) in [("default", Config::default()), ("DEFAULT_TOML", parsed)] {
            assert_eq!(cfg.chat.rag_top_k, 3, "{what}");
            assert_eq!(cfg.chat.rag_budget_tokens, 2000, "{what}");
            assert_eq!(cfg.coder.top_k, 6, "{what}");
            assert_eq!(cfg.coder.step_top_k, 3, "{what}");
            assert_eq!(cfg.coder.index.max_dir_map_lines, 150, "{what}");
            assert!(cfg.coder.index.roots.is_empty(), "{what}");
            assert_eq!(cfg.chat.design_budget_tokens, 4000, "{what}");
            assert_eq!(cfg.chat.why_explain_budget_tokens, 2000, "{what}");
            assert_eq!(cfg.chat.design_agent, "", "{what}");
            assert_eq!(cfg.coder.plan_budget_tokens, 2500, "{what}");
            assert_eq!(cfg.coder.step_budget_tokens, 1500, "{what}");
        }
        let cfg: Config = toml::from_str(
            "[chat]\nrag_budget_tokens = 0\n[coder.index]\nroots = [\"~/src/api\"]\n",
        )
        .unwrap();
        assert_eq!(cfg.chat.rag_budget_tokens, 0);
        assert_eq!(cfg.coder.index.roots, vec!["~/src/api".to_string()]);
        assert!(cfg.coder.index.watch_git, "on unless turned off");
        let d: Config = toml::from_str(DEFAULT_TOML).unwrap();
        assert!(d.coder.index.watch_git && CoderIndexConfig::default().watch_git);
        let (off, _) = Config::from_toml_str("[coder.index]\nwatch_git = false\n").unwrap();
        assert!(!off.coder.index.watch_git);
    }

    /// DEFAULT_TOML is written to disk on first launch. A regression here
    /// would mean every new install ships a broken config, so guard the
    /// parse path with a smoke test. Also pin the defaults that the
    /// embedder dispatch keys off so nobody removes them by accident.
    #[test]
    fn default_toml_parses_and_keeps_embedder_defaults() {
        let cfg: Config = toml::from_str(DEFAULT_TOML).expect("DEFAULT_TOML must parse");
        assert_eq!(cfg.router.embeddings.backend, EmbeddingBackend::Ollama);
        assert_eq!(cfg.router.embeddings.model, "nomic-embed-text");
        assert!(cfg.router.embeddings.bundled.auto_fetch);
        // The lazy-model knobs: DEFAULT_TOML agrees with the struct.
        let d = EmbeddingsConfig::default();
        assert_eq!(cfg.router.embeddings.idle_unload_minutes, 5);
        assert_eq!(d.idle_unload_minutes, 5);
        assert_eq!(cfg.router.embeddings.threads, 4);
        assert_eq!(d.threads, 4);
    }

    /// `[cloud]`: the struct and DEFAULT_TOML agree; `valkey_watch_secs`
    /// (5, 0 = off) parses.
    #[test]
    fn cloud_defaults_and_valkey_watch_secs() {
        let d = Config::default();
        assert_eq!(d.cloud.valkey_watch_secs, 5);
        assert!(!d.cloud.allow_writes);
        let cfg: Config = toml::from_str(DEFAULT_TOML).expect("DEFAULT_TOML must parse");
        assert_eq!(cfg.cloud.valkey_watch_secs, d.cloud.valkey_watch_secs);
        assert_eq!(cfg.cloud.allow_writes, d.cloud.allow_writes);
        assert_eq!(
            cfg.cloud.value_search_max_keys,
            d.cloud.value_search_max_keys
        );
        assert_eq!(cfg.cloud.lambda_log_lines, d.cloud.lambda_log_lines);
        let off: Config = toml::from_str("[cloud]\nvalkey_watch_secs = 0\n").unwrap();
        assert_eq!(off.cloud.valkey_watch_secs, 0);
        let two: Config = toml::from_str("[cloud]\nvalkey_watch_secs = 2\n").unwrap();
        assert_eq!(two.cloud.valkey_watch_secs, 2);
        assert_eq!(two.cloud.value_search_max_keys, 2000, "the rest default");
    }

    /// `[files]` (trash on, sort by name) and the `[ui]` update check (on,
    /// no remote override): the structs and DEFAULT_TOML agree.
    #[test]
    fn files_and_update_check_defaults() {
        let d = Config::default();
        assert!(d.files.trash);
        assert_eq!(d.files.sort, "name");
        assert!(d.ui.update_check);
        assert!(d.ui.update_remote.is_empty());
        let cfg: Config = toml::from_str(DEFAULT_TOML).expect("DEFAULT_TOML must parse");
        assert_eq!(cfg.files.trash, d.files.trash);
        assert_eq!(cfg.files.sort, d.files.sort);
        assert_eq!(cfg.ui.update_check, d.ui.update_check);
        assert_eq!(cfg.ui.update_remote, d.ui.update_remote);
        let off: Config =
            toml::from_str("[files]\ntrash = false\nsort = \"size\"\n[ui]\nupdate_check = false\n")
                .unwrap();
        assert!(!off.files.trash && off.files.sort == "size" && !off.ui.update_check);
    }

    /// Every editor-decoration field defaults as documented, and
    /// DEFAULT_TOML's `[editor]` block agrees with those defaults.
    /// `auto_indent` / `auto_pairs` default on, `format_on_save` takes a
    /// bool or an extension list; DEFAULT_TOML agrees.
    #[test]
    fn editing_aids_and_format_on_save() {
        let d = EditorConfig::default();
        assert!(d.auto_indent && d.auto_pairs);
        assert!(!d.format_on_save.applies_to(Some("rs")));
        let cfg: Config = toml::from_str(DEFAULT_TOML).expect("DEFAULT_TOML must parse");
        assert_eq!(cfg.editor.auto_indent, d.auto_indent);
        assert_eq!(cfg.editor.format_on_save, d.format_on_save);
        let on: Config = toml::from_str("[editor]\nformat_on_save = true\n").unwrap();
        assert!(on.editor.format_on_save.applies_to(None));
        let list: Config =
            toml::from_str("[editor]\nformat_on_save = [\"rs\", \".py\"]\nauto_pairs = false\n").unwrap();
        assert!(list.editor.format_on_save.applies_to(Some("rs")));
        assert!(list.editor.format_on_save.applies_to(Some("py")));
        assert!(!list.editor.format_on_save.applies_to(Some("go")));
        assert!(!list.editor.auto_pairs && list.editor.auto_indent);
    }

    #[test]
    fn editor_decoration_defaults() {
        let d = EditorConfig::default();
        assert_eq!(d.render_whitespace, "boundary");
        assert!(d.indent_guides);
        assert_eq!(d.indent_width, "auto");
        assert!(d.cursor_line);
        assert!(d.trailing_whitespace);
        assert!(d.bracket_pairs);
        assert!(d.rulers.is_empty());
        assert_eq!(d.tab_width, 2);
        assert!(d.wrap);
        assert!(d.fold_gutter);
        assert!(d.warnings().is_empty());

        let cfg: Config = toml::from_str(DEFAULT_TOML).expect("DEFAULT_TOML must parse");
        assert_eq!(cfg.editor.render_whitespace, d.render_whitespace);
        assert_eq!(cfg.editor.rulers, d.rulers);
        assert_eq!(cfg.editor.tab_width, d.tab_width);
        assert_eq!(cfg.editor.fold_gutter, d.fold_gutter);
        assert!(cfg.editor.warnings().is_empty());
    }

    /// Editor pass 2's keys: the struct, its `Default` and DEFAULT_TOML
    /// agree; `diagnostic_text` is `eol` / `off`.
    #[test]
    fn editor_pass_two_defaults() {
        let d = EditorConfig::default();
        assert!(d.inlay_hints && d.git_signs && d.editorconfig && d.breakindent);
        assert!(!d.trim_trailing && !d.cursor_column);
        assert_eq!(d.diagnostic_text, "eol");
        assert!(d.diagnostic_eol());
        assert_eq!(d.scrolloff, 4);
        assert_eq!(d.large_file_kb, 2048);
        assert_eq!(d.theme, "dracula");
        let cfg: Config = toml::from_str(DEFAULT_TOML).expect("DEFAULT_TOML must parse");
        let e = &cfg.editor;
        assert_eq!(
            (e.inlay_hints, e.git_signs, e.editorconfig, e.breakindent),
            (d.inlay_hints, d.git_signs, d.editorconfig, d.breakindent)
        );
        assert_eq!((e.trim_trailing, e.cursor_column), (d.trim_trailing, d.cursor_column));
        assert_eq!(e.diagnostic_text, d.diagnostic_text);
        assert_eq!((e.scrolloff, e.large_file_kb), (d.scrolloff, d.large_file_kb));
        assert_eq!(e.theme, d.theme);
        assert_eq!((d.textwidth, e.textwidth), (80, 80));
        assert_eq!((d.debug_panel_height, e.debug_panel_height), (14, 14));
        let off: Config = toml::from_str("[editor]\ndiagnostic_text = \"off\"\n").unwrap();
        assert!(!off.editor.diagnostic_eol());
        let bad: Config = toml::from_str("[editor]\ndiagnostic_text = \"inline\"\n").unwrap();
        assert_eq!(bad.editor.warnings().len(), 1);
    }

    /// `[profiles] active`: DEFAULT_TOML agrees with the struct (and uses
    /// the new name); empty means `local`.
    #[test]
    fn profiles_active_defaults_to_local() {
        assert!(DEFAULT_TOML.contains("\n[profiles]\nactive = \"local\"\n"));
        assert!(!DEFAULT_TOML.contains("\n[env]\n"));
        let cfg: Config = toml::from_str(DEFAULT_TOML).expect("DEFAULT_TOML must parse");
        assert_eq!(cfg.profiles.active, ProfilesConfig::default().active);
        assert_eq!(Config::default().profiles.starting_profile(), "local");
        let cfg: Config = toml::from_str("[profiles]\nactive = \"dev\"\n").unwrap();
        assert_eq!(cfg.profiles.starting_profile(), "dev");
        let cfg: Config = toml::from_str("[profiles]\nactive = \" \"\n").unwrap();
        assert_eq!(cfg.profiles.starting_profile(), "local");
        // Names are case-insensitive: `QA` starts on `qa`.
        let cfg: Config = toml::from_str("[profiles]\nactive = \"QA\"\n").unwrap();
        assert_eq!(cfg.profiles.starting_profile(), "qa");
    }

    /// `[env]` still loads, as `[profiles]`, with a warning; `[profiles]`
    /// wins when both are there.
    #[test]
    fn the_deprecated_env_table_loads_with_a_warning() {
        let (cfg, w) = Config::from_toml_str("[env]\nactive = \"qa\"\n").unwrap();
        assert_eq!(cfg.profiles.starting_profile(), "qa");
        assert!(w.iter().any(|w| w.contains("[env] is deprecated")), "{w:?}");
        let (cfg, w) =
            Config::from_toml_str("[env]\nactive = \"qa\"\n[profiles]\nactive = \"dev\"\n")
                .unwrap();
        assert_eq!(cfg.profiles.starting_profile(), "dev");
        assert!(w.iter().any(|w| w.contains("ignored")), "{w:?}");
        let (_, w) = Config::from_toml_str("[profiles]\nactive = \"dev\"\n").unwrap();
        assert!(w.is_empty(), "{w:?}");
    }

    #[test]
    fn editor_invalid_render_whitespace_warns() {
        let cfg: Config = toml::from_str(
            "[editor]\nrender_whitespace = \"sideways\"\nindent_width = \"wat\"\n",
        )
        .unwrap();
        let w = cfg.editor.warnings();
        assert_eq!(w.len(), 2, "{w:?}");
        assert!(w[0].contains("render_whitespace"));
        assert!(w[0].contains("boundary"));
        assert!(w[1].contains("indent_width"));
        // The rest of the block keeps its defaults.
        assert!(cfg.editor.bracket_pairs);
        assert_eq!(cfg.editor.tab_width, 2);
    }

    #[test]
    fn editor_rulers_accept_an_integer_array() {
        let cfg: Config = toml::from_str("[editor]\nrulers = [80, 120]\n").unwrap();
        assert_eq!(cfg.editor.rulers, vec![80, 120]);
        let cfg: Config = toml::from_str("[editor]\nrulers = []\n").unwrap();
        assert!(cfg.editor.rulers.is_empty());
    }

    #[test]
    fn resolve_model_matches_id_and_aliases() {
        let agent = AgentConfig {
            models: vec![
                ModelEntry {
                    id: "gpt-4.1".into(),
                    aliases: vec![],
                    ..Default::default()
                },
                ModelEntry {
                    id: "gpt-4o-mini".into(),
                    aliases: vec!["mini".into(), "free".into()],
                    multiplier: 0.0,
                    tier: "free".into(),
                    confirm: false,
                },
            ],
            ..Default::default()
        };
        assert_eq!(agent.resolve_model("gpt-4o-mini").unwrap().multiplier, 0.0);
        assert_eq!(agent.resolve_model("mini").unwrap().id, "gpt-4o-mini");
        assert_eq!(agent.resolve_model("free").unwrap().tier, "free");
        assert!(agent.resolve_model("nope").is_none());
    }

    #[test]
    fn effective_default_model_falls_through_layers() {
        // default_model wins when set.
        let a = AgentConfig {
            default_model: Some("a".into()),
            model: Some("b".into()),
            ..Default::default()
        };
        assert_eq!(a.effective_default_model().as_deref(), Some("a"));

        // Falls back to legacy `model` field for back-compat.
        let b = AgentConfig {
            default_model: None,
            model: Some("legacy".into()),
            ..Default::default()
        };
        assert_eq!(b.effective_default_model().as_deref(), Some("legacy"));

        // Falls back to first models entry when neither is set.
        let c = AgentConfig {
            default_model: None,
            model: None,
            models: vec![ModelEntry {
                id: "only-one".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(c.effective_default_model().as_deref(), Some("only-one"));

        // None when no source has anything.
        let d = AgentConfig::default();
        assert!(d.effective_default_model().is_none());
    }

    #[test]
    fn policy_roles_round_trip_via_toml() {
        let src = r#"
            [policy.roles.review]
            agent = "claude"
            model = "opus"
            confirm = true
        "#;
        let cfg: Config = toml::from_str(src).unwrap();
        let bind = cfg.policy.roles.get("review").unwrap();
        assert_eq!(bind.agent, "claude");
        assert_eq!(bind.model, "opus");
        assert_eq!(bind.confirm, Some(true));
    }

    #[test]
    fn agents_with_role_keeps_config_order() {
        let src = r#"
            [[agents]]
            name = "a"
            kind = "echo"
            roles = ["chat"]

            [[agents]]
            name = "local"
            kind = "local"
            roles = ["commit", "pr_comment"]

            [[agents]]
            name = "copilot-cheap"
            kind = "acp"
            roles = ["commit"]

            [[agents]]
            name = "copilot"
            kind = "acp"
            roles = ["pr_comment", "commit"]
        "#;
        let cfg: Config = toml::from_str(src).unwrap();
        let names = |role: &str| -> Vec<String> {
            cfg.agents_with_role(role)
                .iter()
                .map(|a| a.name.clone())
                .collect()
        };
        assert_eq!(names("commit"), ["local", "copilot-cheap", "copilot"]);
        assert_eq!(names("pr_comment"), ["local", "copilot"]);
        assert!(names("review").is_empty());
        assert_eq!(cfg.agent_with_role("commit").unwrap().name, "local");
    }

    /// The published models: v3 is `[router.local]`'s default (its consts),
    /// v4 the PR model; the template's commented two-agent example, once
    /// uncommented, parses into `local` (commit) and `local-pr` (v4,
    /// pr_comment).
    #[test]
    fn published_local_models_and_the_pr_agent_example() {
        let d = LocalLlmConfig::default();
        let v3 = published_local(LOCAL_MODEL).unwrap();
        assert_eq!(v3.release_tag, d.release_tag);
        assert_eq!([v3.asset.to_string()], d.release_asset.as_slice());
        assert_eq!(v3.sha256, d.sha256);
        let v4 = published_local(" llama3.2-3b-v4 ").unwrap();
        assert_eq!(v4.name, LOCAL_PR_MODEL);
        assert_eq!(v4.release_tag, "models-v4");
        assert_eq!(v4.asset, "llama3.2-3b-v4.tar.gz");
        assert_eq!(
            v4.sha256,
            "7912073b4aeefc212d5a6ae91f4cd068451dc8343dc46b7ca8ea87de74a0ade0"
        );
        assert_eq!(published_local("llama3.2-3b-v2"), None);
        assert_eq!(published_local("mine"), None);
        let at = DEFAULT_TOML.find("# name  = \"local\"").unwrap();
        let block: String = DEFAULT_TOML[at - "# [[agents]]\n".len()..]
            .lines()
            .take_while(|l| l.starts_with('#') && !l.starts_with("# At home"))
            .map(|l| format!("{}\n", l.trim_start_matches('#').trim_start()))
            .collect();
        let cfg: Config = toml::from_str(&block).unwrap();
        let shape: Vec<_> = cfg
            .agents
            .iter()
            .map(|a| {
                (
                    a.name.as_str(),
                    a.kind.as_str(),
                    a.model.as_deref(),
                    a.roles.clone(),
                )
            })
            .collect();
        assert_eq!(
            shape,
            [
                ("local", "local", None, vec!["commit".to_string()]),
                (
                    "local-pr",
                    "local",
                    Some(LOCAL_PR_MODEL),
                    vec!["pr_comment".to_string()]
                ),
            ]
        );
    }

    #[test]
    fn router_local_defaults_parse_and_default_toml_round_trips() {
        // The shipped document's block is exactly the defaults.
        let shipped: Config = toml::from_str(DEFAULT_TOML).unwrap();
        assert_eq!(shipped.router.local, LocalLlmConfig::default());
        let (loaded, warnings) = Config::from_toml_str(DEFAULT_TOML).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(loaded.router.local, LocalLlmConfig::default());
        let d = LocalLlmConfig::default();
        assert_eq!(d.idle_unload_minutes, 15);
        assert_eq!(d.max_tokens, 512);
        assert_eq!(d.ctx, 8192);
        assert_eq!(d.release_tag, "models-v3");
        assert_eq!(d.release_repo, "dhishumb/kludge");
        assert_eq!(d.max_change_lines, 400);
        assert_eq!(d.max_prompt_tokens, 2500);
        assert!(d.pr_guard);
        // The pre-7.2 key still reads.
        let older: Config = toml::from_str("[router.local]\nmax_changed_lines = 300\n").unwrap();
        assert_eq!(older.router.local.max_change_lines, 300);
        assert_eq!(d.chat_budget_tokens, 700);
        assert_eq!(d.chat_rag_tokens, 0);
        // The published model: models-v3's one tarball and its sha.
        assert_eq!(d.model, "llama3.2-3b-v3");
        assert_eq!(d.release_asset, ["llama3.2-3b-v3.tar.gz"]);
        assert_eq!(
            d.sha256,
            "ca7e038105cdcb7dc47c00a737ef7ee14c6b13e18a407a7c55f4b5a7be47240c"
        );
        assert_eq!(LOCAL_PREVIOUS, ["llama3.2-3b-v2"]);
        assert!(d.path.is_empty());
        // An older document (no [router.local]) parses unchanged, onto the
        // defaults.
        let old: Config = toml::from_str("[router]\nmode = \"rules\"\n").unwrap();
        assert_eq!(old.router.local, LocalLlmConfig::default());
        assert_eq!(old.router.mode, "rules");
        // A document that sets the keys keeps its values: the 6.0..=6.3
        // template's empty block stays "no model".
        let template_63: Config = toml::from_str(
            "[router.local]\nmodel = \"\"\npath = \"\"\nrelease_repo = \"dhishumb/kludge\"\n\
             release_tag = \"models-v2\"\nrelease_asset = []\nsha256 = \"\"\nidle_unload_minutes = 15\n",
        )
        .unwrap();
        let l = &template_63.router.local;
        assert!(l.model.is_empty() && l.release_asset.is_empty() && l.sha256.is_empty());
        assert_eq!(l.model_path(std::path::Path::new("/m")), None);
        let own: Config = toml::from_str(
            "[router.local]\nmodel = \"mine\"\nrelease_asset = [\"a.gguf\"]\nsha256 = \"abc\"\n",
        )
        .unwrap();
        assert_eq!(own.router.local.model, "mine");
        assert_eq!(own.router.local.sha256, "abc");
        assert_eq!(own.router.local.release_asset, ["a.gguf"]);
        // The default model reaches a turn only through a `kind = "local"`
        // agent, and the shipped document configures none.
        assert!(shipped.agents.iter().all(|a| a.kind != "local"));
        assert!(Config::default().agents.iter().all(|a| a.kind != "local"));
        // A partial block keeps the rest default; a list of parts parses.
        let set: Config = toml::from_str(
            "[router.local]\nmodel = \"qwen3-4b\"\nrelease_asset = [\"m.part1\", \"m.part2\"]\nidle_unload_minutes = 0\n",
        )
        .unwrap();
        assert_eq!(set.router.local.release_asset, ["m.part1", "m.part2"]);
        assert_eq!(set.router.local.max_tokens, 512);
        assert!(set.router.local.idle_unload().is_zero());
        let dir = std::path::Path::new("/m");
        assert_eq!(
            set.router.local.model_path(dir).unwrap(),
            std::path::Path::new("/m/llm/qwen3-4b/model.gguf")
        );
        assert_eq!(
            LocalLlmConfig::default().model_path(dir).unwrap(),
            std::path::Path::new("/m/llm/llama3.2-3b-v3/model.gguf")
        );
        let none = LocalLlmConfig {
            model: String::new(),
            ..LocalLlmConfig::default()
        };
        assert_eq!(none.model_path(dir), None);
        let explicit = LocalLlmConfig {
            path: "/x/y.gguf".into(),
            ..set.router.local.clone()
        };
        assert_eq!(explicit.model_path(dir).unwrap(), std::path::Path::new("/x/y.gguf"));
    }

    /// A models dir under the temp dir, removed on drop.
    struct ModelsDir(PathBuf);
    impl ModelsDir {
        fn new(tag: &str) -> Self {
            let d = std::env::temp_dir()
                .join(format!("kludge-local-resolve-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Self(d)
        }
        fn install(&self, model: &str) -> PathBuf {
            let dir = self.0.join("llm").join(model);
            std::fs::create_dir_all(&dir).unwrap();
            let gguf = dir.join("model.gguf");
            std::fs::write(&gguf, b"gguf").unwrap();
            gguf
        }
        fn gguf(&self, model: &str) -> PathBuf {
            self.0.join("llm").join(model).join("model.gguf")
        }
    }
    impl Drop for ModelsDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_default_model_resolves_v3_when_installed() {
        let m = ModelsDir::new("v3");
        m.install("llama3.2-3b-v2");
        let v3 = m.install(LOCAL_MODEL);
        let got = LocalLlmConfig::default().resolve_model(&m.0).unwrap();
        assert_eq!(
            got,
            LocalModelPath {
                path: v3,
                stands_in_for: None
            }
        );
    }

    #[test]
    fn the_default_model_falls_back_to_an_installed_v2() {
        let m = ModelsDir::new("v2");
        let v2 = m.install("llama3.2-3b-v2");
        let want = LocalModelPath {
            path: v2,
            stands_in_for: Some(LOCAL_MODEL),
        };
        // Absent from the document (the struct default) or saved as the
        // default's own name: both are "the default".
        assert_eq!(LocalLlmConfig::default().resolve_model(&m.0).unwrap(), want);
        let saved: Config = toml::from_str("[router.local]\nmodel = \"llama3.2-3b-v3\"\n").unwrap();
        assert_eq!(saved.router.local.resolve_model(&m.0).unwrap(), want);
        let absent: Config = toml::from_str("[router.local]\nmax_tokens = 256\n").unwrap();
        assert_eq!(absent.router.local.resolve_model(&m.0).unwrap(), want);
    }

    #[test]
    fn the_default_model_with_nothing_installed_names_v3() {
        let m = ModelsDir::new("none");
        let got = LocalLlmConfig::default().resolve_model(&m.0).unwrap();
        assert_eq!(
            got,
            LocalModelPath {
                path: m.gguf(LOCAL_MODEL),
                stands_in_for: None
            }
        );
    }

    #[test]
    fn an_explicit_model_never_falls_back() {
        let m = ModelsDir::new("explicit-model");
        m.install("llama3.2-3b-v2");
        let other = LocalLlmConfig {
            model: "qwen3-4b".into(),
            ..LocalLlmConfig::default()
        };
        assert_eq!(
            other.resolve_model(&m.0).unwrap(),
            LocalModelPath {
                path: m.gguf("qwen3-4b"),
                stands_in_for: None
            }
        );
        // Naming v2 itself is just v2.
        let v2 = LocalLlmConfig {
            model: "llama3.2-3b-v2".into(),
            ..LocalLlmConfig::default()
        };
        assert_eq!(v2.resolve_model(&m.0).unwrap().stands_in_for, None);
    }

    #[test]
    fn an_explicit_path_never_falls_back() {
        let m = ModelsDir::new("explicit-path");
        m.install("llama3.2-3b-v2");
        let own = m.0.join("mine.gguf");
        let cfg = LocalLlmConfig {
            path: own.display().to_string(),
            ..LocalLlmConfig::default()
        };
        assert_eq!(
            cfg.resolve_model(&m.0).unwrap(),
            LocalModelPath {
                path: own,
                stands_in_for: None
            }
        );
        let none = LocalLlmConfig {
            model: String::new(),
            ..LocalLlmConfig::default()
        };
        assert_eq!(none.resolve_model(&m.0), None);
    }

    #[test]
    fn second_look_settings_default_and_parse() {
        let d = AgentConfig::default();
        assert_eq!(d.second_look, 3);
        assert_eq!(d.second_look, SECOND_LOOK_SECTIONS);
        assert!(d.second_look_guard);
        assert_eq!(d.second_look_guard, SECOND_LOOK_GUARD);
        assert_eq!(d.second_look_mode, SecondLookMode::Force);
        let parsed: Config = toml::from_str(
            "[[agents]]\nname = \"d\"\nkind = \"local\"\n\n\
             [[agents]]\nname = \"a\"\nkind = \"local\"\nsecond_look_mode = \"ask\"\n\n\
             [[agents]]\nname = \"i\"\nkind = \"local\"\nsecond_look_mode = \"insist\"\n\n\
             [[agents]]\nname = \"f\"\nkind = \"local\"\nsecond_look = 3\nsecond_look_mode = \"force\"\n",
        )
        .unwrap();
        let mode = |n: &str| parsed.agent(n).unwrap().second_look_mode;
        assert_eq!(mode("d"), SecondLookMode::Force);
        assert_eq!(parsed.agent("d").unwrap().second_look, 3);
        assert_eq!(mode("a"), SecondLookMode::Ask);
        assert_eq!(mode("i"), SecondLookMode::Insist);
        assert_eq!(mode("f"), SecondLookMode::Force);
        assert_eq!(parsed.agent("f").unwrap().second_look, 3);
        assert!(
            toml::from_str::<Config>("[[agents]]\nname = \"x\"\nsecond_look_mode = \"maybe\"\n")
                .is_err()
        );
    }

    #[test]
    fn local_defaults_to_search() {
        let parsed: Config = toml::from_str(
            "[[agents]]\nname = \"local\"\nkind = \"local\"\n\n\
             [[agents]]\nname = \"copilot\"\nkind = \"acp\"\n\n\
             [[agents]]\nname = \"o\"\nkind = \"ollama\"\n\n\
             [[agents]]\nname = \"big\"\nkind = \"acp\"\nhelp = \"retrieved\"\n\n\
             [[agents]]\nname = \"small-full\"\nkind = \"local\"\nhelp = \"full\"\n\n\
             [[agents]]\nname = \"gen\"\nkind = \"local\"\nhelp = \"retrieved\"\n\n\
             [[agents]]\nname = \"s\"\nkind = \"acp\"\nhelp = \"Search\"\n",
        )
        .unwrap();
        let mode = |n: &str| parsed.agent(n).unwrap().help_mode();
        assert_eq!(mode("local"), HelpMode::Search);
        assert_eq!(mode("copilot"), HelpMode::Full);
        assert_eq!(mode("o"), HelpMode::Full);
        // An explicit value wins, either way.
        assert_eq!(mode("big"), HelpMode::Retrieved);
        assert_eq!(mode("small-full"), HelpMode::Full);
        assert_eq!(mode("gen"), HelpMode::Retrieved);
        assert_eq!(mode("s"), HelpMode::Search);
        // Every kind of the shipped document keeps 6.0's behaviour.
        let shipped: Config = toml::from_str(DEFAULT_TOML).unwrap();
        for a in &shipped.agents {
            assert!(a.help.is_none(), "{}", a.name);
            assert_eq!(a.help_mode(), HelpMode::Full, "{}", a.name);
        }
        let echo = AgentConfig::default();
        assert_eq!(echo.help_mode(), HelpMode::Full);
        let bogus = AgentConfig {
            kind: "local".into(),
            help: Some("sometimes".into()),
            ..Default::default()
        };
        assert_eq!(bogus.help_mode(), HelpMode::Search, "an unknown value counts as unset");
    }

    /// Plan test 1: two `[[chat.help_docs]]` tables parse; a relative path,
    /// a duplicate name, `kludge` and a bad name are each refused naming
    /// the line; a document without the table parses unchanged.
    #[test]
    fn chat_help_docs_parse_and_refuse_with_the_line() {
        let two = "[chat]\nmax_tokens = 4096\n\n\
                   [[chat.help_docs]]\nname = \"plyterm\"\nabout = \"a terminal\"\n\
                   docs = [\"~/src/plyterm/README.md\", \"/opt/plyterm/docs\"]\n\n\
                   [[chat.help_docs]]\nname = \"ermine\"\ndocs = [\"~\"]\n";
        let (cfg, _) = Config::from_toml_str(two).unwrap();
        let d = &cfg.chat.help_docs;
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].name, "plyterm");
        assert_eq!(d[0].about, "a terminal");
        assert_eq!(d[1].about, "", "about is optional");
        if let Some(home) = std::env::var_os("HOME") {
            let r = d[0].resolved_docs();
            assert_eq!(r[0], PathBuf::from(&home).join("src/plyterm/README.md"));
            assert_eq!(r[1], PathBuf::from("/opt/plyterm/docs"));
            assert_eq!(d[1].resolved_docs()[0], PathBuf::from(&home));
        }
        let (loaded, warn) = Config::load_from(two, &no_profiles);
        assert_eq!(warn, None);
        assert_eq!(loaded.chat.help_docs, cfg.chat.help_docs);

        let refused = |doc: &str, line: usize, what: &str| {
            let e = Config::from_toml_str(doc).unwrap_err();
            assert!(
                e.contains(&format!("[[chat.help_docs]] line {line}:")),
                "{e}"
            );
            assert!(e.contains(what), "{e}");
            // The full load refuses it too (a warning, the defaults).
            let (c, w) = Config::load_from(doc, &no_profiles);
            assert!(c.chat.help_docs.is_empty());
            assert!(w.unwrap().contains(what));
        };
        refused(
            "[[chat.help_docs]]\nname = \"plyterm\"\n\
             docs = [\"/abs/README.md\",\n  \"docs/USER_GUIDE.md\"]\n",
            4,
            "\"docs/USER_GUIDE.md\" is relative",
        );
        refused(
            "[[chat.help_docs]]\nname = \"a\"\n\n[[chat.help_docs]]\nname = \"a\"\n",
            5,
            "\"a\" is used twice",
        );
        refused(
            "[[chat.help_docs]]\nname = \"kludge\"\n",
            2,
            "\"kludge\" is taken",
        );
        refused(
            "[chat]\n\n[[chat.help_docs]]\nabout = \"x\"\nname = \"Ply Term\"\n",
            5,
            "\"Ply Term\" must be lowercase",
        );
        refused(
            "[[chat.help_docs]]\nabout = \"no name\"\n",
            1,
            "\"\" must be lowercase",
        );

        // No table: nothing configured; the shipped document's commented
        // example, uncommented, parses.
        let (none, _) = Config::from_toml_str("[chat]\nmax_tokens = 100\n").unwrap();
        assert!(none.chat.help_docs.is_empty());
        let (shipped, _) = Config::from_toml_str(DEFAULT_TOML).unwrap();
        assert!(shipped.chat.help_docs.is_empty());
        let example: String = DEFAULT_TOML
            .lines()
            .skip_while(|l| !l.starts_with("# [[chat.help_docs]]"))
            .take_while(|l| l.starts_with('#'))
            .map(|l| format!("{}\n", l.trim_start_matches("# ")))
            .collect();
        let (ex, _) = Config::from_toml_str(&example).unwrap();
        assert_eq!(ex.chat.help_docs.len(), 1, "{example}");
        assert_eq!(ex.chat.help_docs[0].name, "plyterm");
    }
}

#[cfg(test)]
mod template_tests;
