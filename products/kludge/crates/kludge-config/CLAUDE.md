# kludge-config — the `config` document's schema

Owns the schema for the kludge runtime config: chat / router /
agents / coder / explorer / notes / network. The text itself lives in
the config store (`kludge_storage::ConfigStore`, document `config`);
this crate is text in, `Config` out — it reads no file except an
explicit override. Config-overlay merge happens before
deserialization.

## Parsing

- `Config::from_toml_str(text)` — one document, no overlay, with the
  loader's sanitizing (`which_key_delay_ms`) and editor warnings.
  `Err` is the deserializer's message; the Settings tab / `kludge
  config import` validate with it. A profile overlay is a partial
  config, so it validates here too.
- `Config::load_from(base, &profile_text)` — the full load: parse,
  pick the profile, deep-merge its overlay, deserialize. Never fails:
  a broken base gives `Config::default()` + a warning.
- `Config::override_path()` — `$KLUDGE_CONFIG_PATH`, an override file
  that wins over the store. Tests and isolated daemons only;
  `kludge-core`'s `config_hub` does the reading.

## Config overlay (`[profile]`)

When `[profile] active` is non-empty (or `$KLUDGE_PROFILE` is set),
`load_from` deep-merges the overlay: the `profile:<name>` document
(looked up through the caller's `profile_text` closure), or
`<[profile] dir>/<name>.toml` when `dir` is set explicitly. Env var
wins over the in-file `active`.

Profile failures (missing, bad TOML) are non-fatal — surfaced as
warnings, base config still loads.

## DEFAULT_TOML

`pub const DEFAULT_TOML` is the verbatim commented template: what the
`config` document loads while none is saved (it is never written as a
row, so a new release's defaults reach anyone who never saved), and
what `kludge config edit` starts from. `kludge init` (in `kludge-core`) reuses it as the base it
mutates so the init wizard's output keeps all the inline docs +
`[[agents]]` examples intact.

**Every accepted key is in it**, live or as a commented line with its
default and a few words; keys that parse but nothing reads sit under
(or carry) "accepted, currently no effect". A saved document is never
rewritten for this: `kludge config export --defaults [doc]` (kludge-core
`config_cmd::defaults_text`) prints the built-in text whatever is saved.
`template_tests.rs` holds it there: `every_accepted_key_is_in_default_toml`
serializes a sample `Config` (the default plus struct literals with no
`..Default::default()` for the `Option` / map / `[[...]]` parts, so a new
field fails to compile until it is in the sample) and walks it to dotted
paths, then scans the template (one leading `#` stripped, `[x]` / `[[x]]`
headers tracked, `[[x]]` as `x[]`); `default_toml_lists_no_unknown_key` is
the reverse; `default_toml_parses_to_the_default_config` (agents and
routes compared by name / count). A prose line in the template must not
start with `word =` - the scanner reads it as a key. A live empty header
for a table whose container default differs from its own `Default`
(`[coder.ship]`: `llm_derive_timeout_ms` 8000 vs 0) would change the
parsed default - keep such headers commented.

If you refactor `DEFAULT_TOML` lines that `init.rs::render_config`
keys off (`backend    = "ollama"`, `model      = "nomic-embed-text"`,
`# [profile]` block), update the anchor-line test in
`crates/kludge-core/src/init.rs` so the wizard doesn't silently
no-op.

## Sections

- `[chat]` — default routing, broadcast strategy, RAG (`rag_top_k` 3,
  `rag_budget_tokens` 2000) and, since K3 (5.2), `design_budget_tokens`
  (4000: `!design`'s pack), `why_explain_budget_tokens` (2000: `!why
  --explain`'s pack) and `design_agent` (`""` = routed like any turn).
  `[coder] plan_budget_tokens` (2500) / `step_budget_tokens` (1500) cap
  the `!agent` planner's / each step's packed context (0 = no cap
  everywhere). Each is in `ChatConfig` / `CoderConfig`, their `Default`,
  `DEFAULT_TOML` and `retrieval_defaults_fit_an_8k_window`.
  `[[chat.help_docs]]` (`Vec<HelpDocs { name, about, docs }>`, default
  empty, a commented example in `DEFAULT_TOML`): the other tools the
  local help chat answers for; `HelpDocs::resolved_docs()` expands `~`.
  `from_value` refuses (an `Err`, so the full load falls back with a
  warning) a name that is not lowercase `[a-z0-9-]+`, a duplicate,
  `kludge`, or a `docs` path not absolute / `~/` - naming the line in the
  document's text (`[[chat.help_docs]] line 7: ...`, `help_docs_line`).
  Test: `chat_help_docs_parse_and_refuse_with_the_line`.
- `[router]` — rules vs. embeddings mode + fallback.
- `[router.embeddings]` — backend pick, `idle_unload_minutes` (5; 0 =
  keep the bundled model resident), `threads` (4; 0 = ORT default),
  + sub-sections for
  `openai_compat` / `bundled`.
- `[router.local]` (`LocalLlmConfig`, 6.0, all serde defaults so an older
  document loads unchanged) — the in-process LLM behind `kind = "local"`
  agents: `model` (dir name under `<models>/llm/`; empty = none), `path`
  (a GGUF, wins), `release_repo` / `release_tag` (`models-v3`) /
  `release_asset` (a list: parts joined on fetch) / `sha256` (of the
  whole), `idle_unload_minutes` (15; 0 = keep), `max_tokens` (512), `ctx`
  (8192), `threads` (0 = one per core), `compute` (`auto` / `cpu` /
  `metal`), and the Git tab's size routing: `max_change_lines` (400,
  7.2; `#[serde(alias = "max_changed_lines")]`, so an older document's
  value still reads), `pr_guard` (true), `commit_budget` (400); the chat (6.3):
  `chat_budget_tokens` (700: a retrieved turn's excerpts, chars / 3.5)
  and `chat_rag_tokens` (0: no code RAG for a local chat turn unless set;
  `max_prompt_tokens` also caps a local chat turn's message). `model_path(models
  dir)`, `idle_unload()`. The model keys default to the published model
  (`LOCAL_MODEL` `llama3.2-3b-v3`, `LOCAL_ASSET`
  `llama3.2-3b-v3.tar.gz`, `LOCAL_SHA256`); `DEFAULT_TOML` carries the
  same block. `PUBLISHED_LOCAL` (7.5) is every published local model,
  `PublishedLocal { name, release_tag, asset, sha256 }` (`&'static str`):
  v3 from the `LOCAL_*` consts (`models-v3`) and `LOCAL_PR_MODEL`
  `llama3.2-3b-v4` (`models-v4`, one tarball, its sha) - the PR model
  (drafts 96% grounded vs v3's 91%; help 59% vs 61%, so `LOCAL_MODEL`
  stays v3). `published_local(name)` finds one by directory name;
  kludge-core's `fetch-models --llm` reads it (agent models, `--model`,
  `--from <asset>`). `DEFAULT_TOML`'s commented "Commit messages and PR
  comments" example is two agents, `local` (commit) and `local-pr`
  (`model = "llama3.2-3b-v4"`, pr_comment). Test:
  `published_local_models_and_the_pr_agent_example` (v3 = the defaults,
  v4's tag / asset / sha, the uncommented example parses). `LOCAL_PREVIOUS` (`["llama3.2-3b-v2"]`, newest first) are
  the earlier defaults: `resolve_model(models dir)` (`path` wins, no
  fallback; else `resolve_named_model(dir, model)`) gives the newest of
  them whose `model.gguf` exists while the default's is missing - only
  when `model` is the default (absent or equal to `LOCAL_MODEL`), never
  for another name - as `LocalModelPath { path, stands_in_for:
  Some(LOCAL_MODEL) }`; nothing installed is the default's own path.
  Tests: `the_default_model_resolves_v3_when_installed`,
  `the_default_model_falls_back_to_an_installed_v2`,
  `the_default_model_with_nothing_installed_names_v3`,
  `an_explicit_model_never_falls_back`, `an_explicit_path_never_falls_back`. A document that sets the keys keeps them (the 6.0-6.3
  template's `model = ""` stays "no model"). Nothing reads the model but
  a `kind = "local"` agent's turn, and no default agent is local. Test:
  `router_local_defaults_parse_and_default_toml_round_trips` (struct =
  `DEFAULT_TOML`, an old document, the old template's empty block,
  explicit values, no local agent by default, a partial block, the
  paths).
- `Config::agents_with_role(role)` — every holder of a role in config
  order (the Git tab's draft walk); `agent_with_role` is still the first.
  Test: `agents_with_role_keeps_config_order`.
- `[[agents]]` — ollama / claude / copilot / aider / azure-oauth / local
  table. Each carries `models[]`, `policy`, `roles`, weight. A `local`
  agent's `model` overrides `[router.local]`'s (a dir name or a `.gguf`
  path). `help` (6.3, `Option<String>`, serde default, never serialized
  when unset): `"full"` / `"retrieved"` / `"search"` (7.6);
  `AgentConfig::help_mode()` -> `HelpMode`, unset or unknown = `Search`
  for `kind = "local"` (7.6; it was `Retrieved`: a help question is
  answered by kludge-core's key search, no model), `Full` for every other
  kind, so every other agent keeps its behaviour. Test:
  `local_defaults_to_search`. `second_look` (`usize`,
  `SECOND_LOOK_SECTIONS` 3; 0 = off) / `second_look_guard` (`bool`,
  `SECOND_LOOK_GUARD` true): a local help turn's second look before the
  "not covered" refusal (kludge-agents `local.rs`); read only by `kind =
  "local"`, in `AgentConfig::default()` and the `DEFAULT_TOML` comment.
  `second_look_mode` (`SecondLookMode`: `"force"` - default - /
  `"insist"` / `"ask"`, lowercase serde enum; an unknown value is a parse
  error). The defaults (force, 3 sections, guard on) are the measured
  best (kludge chat 68% -> 80% 2s + 3s; `docs/guides/local-model.md`).
  Test: `second_look_settings_default_and_parse`.
- `[coder]` — index + RAG + run / ship config. `auto_index` (default
  `true`): the Editor posts `IndexProject` the first time it opens a file
  in a project (a `.git` / `.kludge` / `.hg` / `.svn` root, never a
  fallback root like `~` or `/etc`); off, it posts none (`!index` / `kludge
  kg index` are unaffected). `INDEX_DEFAULT_EXCLUDES` (8.3): the
  gitignore lines the index walk always applies first (lock files,
  minified files / maps, `vendor/`, Python environments and caches,
  coverage, web build dirs, `__snapshots__/`, IDE folders,
  `.terraform/`, `.gradle/`, the old `exclude` defaults) - not part of
  `[coder.index] exclude`'s default, so a document saved with the old
  list still gets them; `[coder.index] exclude` (gitignore syntax since
  8.3) comes after, and a `!pattern` there re-includes one
  (kludge-kg `Excludes::for_index`). `[coder.index]
  watch_git` (5.1, default `true`): the server re-indexes a root when its
  checked-out branch moves (`.git/HEAD`, the ref it names,
  `packed-refs`, polled every 30 s; kludge-core `index_upgrade.rs`);
  test `retrieval_defaults_fit_an_8k_window`.
- `[editor]` — leader, line numbers, which-key delay, the reading-aid
  decorations (`render_whitespace`, `indent_guides`,
  `unicode_whitespace_glyphs`, `cursor_line`,
  `trailing_whitespace`, `bracket_pairs`, `rulers`, `tab_width`,
  `wrap`) and `fold_gutter` (default `true`: `+` / `-` fold markers
  left of the line numbers; folding keys work either way), and
  `detached_shed_minutes` (5; 0 = never: how long a session may sit
  with no client before `App::tick_attach` calls `Tab::shed_caches`;
  `EditorConfig::detached_shed()` gives the `Option<Duration>`), the
  insert-mode aids `auto_indent` / `auto_pairs` (both `true`) and
  `format_on_save` (`FormatOnSave`, untagged: `false` (default) / `true`
  / `["rs", "py"]`; `applies_to(ext)`; test
  `editing_aids_and_format_on_save`), and editor pass 2's `inlay_hints`
  (`true`), `diagnostic_text` (`"eol"` / `"off"`; `diagnostic_eol()`,
  a warning otherwise), `git_signs` (`true`), `scrolloff` (4),
  `trim_trailing` (`false`), `large_file_kb` (2048; 0 = never), `theme`
  (`"dracula"`), `editorconfig` (`true`), `breakindent` (`true`),
  `cursor_column` (`false`), `textwidth` (80), `debug_panel_height`
  (14; the editor clamps it to 6 at least) - test
  `editor_pass_two_defaults`. New keys
  go in `EditorConfig`, its `Default`, `DEFAULT_TOML`'s `[editor]`
  block, and `editor_decoration_defaults` — that test keeps the three
  in agreement.
- `[explorer]`, `[notes]` — per-tab.
- `[git]` — `repos` (scan roots) and `commands` (`Vec<GitCommand>`:
  `{ key, name, command, confirm }`, default empty; `DEFAULT_TOML`
  shows a commented `[[git.commands]]` example): the Git tab's custom
  keys - `command` runs through `sh -c` with `{sha}` / `{branch}` /
  `{file}` filled in; the tab validates keys against its built-ins
  (`kludge-tab-git` `ops::custom::validate`). Test:
  `git_commands_default_empty_and_parse`.
- `[files]` — `FilesConfig { trash (true), sort ("name") }`: the Files
  tab's `dd` / `D` go to the OS trash (`X` is the permanent delete), and
  its starting sort (`name` / `modified` / `size` / `extension`).
- `[ui] update_check` (true) / `update_remote` ("") — the server's daily
  `git ls-remote --tags` against the install checkout (`~/.kludge/
  install.json`) or the given remote; `kludge-core`'s `update_check.rs`.
  Test: `files_and_update_check_defaults` (struct = `DEFAULT_TOML`).
- `[http]` — `watch_linked` (default `false`): the HTTP tab watches
  collections linked to Bruno folders and re-reads one when its files
  change (`R` re-reads either way); `tree_start` (`TreeStart`:
  `"collapsed"` - the default -, `"open"`, `"remember"`): how the
  collections tree starts, applied once at the first `config_changed`;
  `history_body_kb` (default 256; `HttpConfig` has a hand-written
  `Default` for it): each request-history entry keeps its response body
  up to this many KB (`http/history_body`), 0 keeps none.
  Read through `Tab::config_changed` (kludge-core calls it once when it
  builds the tab). `[http.providers]` (`ProvidersConfig`, all serde
  defaults so an older document loads): `valkey`, `prefix` (the
  checkbox is off while either is empty: `missing()`; `valkey =
  "profile"` is the profile's own `VALKEY_URL` / `VALKEY_HOST`, an
  `[aws]` cache is named by its cache name), `schema_field`
  (`"schema"`), `collection` (`"providers"`: searched first for the
  runprovider request), `header` (`"security_context"`),
  `security_context` (`""`, a long JSON in a `'''` literal). `url` was
  removed after 5.8.2 (the runprovider request's own URL is used); no
  `deny_unknown_fields`, so a document with it still loads. Test
  `http_providers_default_off_and_parse` (struct = `DEFAULT_TOML`, an old
  `url = "x"` document parses).
- `[notes]` (`NotesConfig`) — `vault` (default empty = off): a folder
  every note is also kept in as `<vault>/<category>/<slug>.md`, synced
  both ways by one worker per folder (a relative path is against the
  session's directory, `~` expands); `trash_days` (30, `0` = never):
  trashed notes older than this are purged when the Notes tab starts;
  `templates` (`"templates"`): the category whose notes `n` offers as
  templates (its `daily` note seeds `<leader> d`); `decisions_category`
  (`"decisions"`, K2): where decision notes are filed (the `decision`
  template, the editor's `<leader> t d`, `kludge notes add --template
  decision`). Read through `Tab::config_changed` (the Notes constructor
  calls it). `[editor] note_links` (`false`, K2): the editor's dim `N
  notes` at the end of a linked definition line.
- `[cloud]` — `allow_writes` (default `false`): the Cloud tab's put /
  delete (`P` / `D`) run only when on, and confirm even then;
  `value_search_max_keys` (default 2000): how many listed keys the
  Valkey `?` value search reads; `lambda_log_lines` (default 200): how
  many of a function's last log lines the Lambda view's Logs section
  reads; `valkey_watch_secs` (default 5, 0 = off): the Valkey `w`
  watch's interval (test `cloud_defaults_and_valkey_watch_secs`). Read
  through `Tab::config_changed` (kludge-core calls it once when it
  builds the tab).
- `[lsp]` — `idle_shutdown_minutes` (10; 0 = never). `LspConfig::
  idle_shutdown()` gives the `Option<Duration>`; `Services::with_embed`
  hands it to `LspManager::set_idle_shutdown` and starts the reaper.
- `[search]` — the shell's workspace search modal. `ask_agent`
  names the `[[agents]]` entry that answers Ask mode (one-shot, off
  the chat transcript); empty = `Config::default_agent()`.
  `Config::search_ask_agent()` does the resolution.
  `exclude` (default `[]`; `DEFAULT_TOML` shows `["target/", "*.lock",
  "node_modules/"]` commented out) — gitignore-syntax patterns the
  modal's Files / Text walks and the coder index's `!index` walk skip,
  on top of the per-repo `.kludge/search-ignore`
  (`kludge_agents::walk::Excludes`). kludge-core hands it to
  `Index::set_search_exclude` at startup and on reload.
  `search_exclude_is_empty_by_default_and_parses` keeps the default,
  the commented example and parsing in agreement.
  `rag_budget_tokens` (default `0` = `[chat] rag_budget_tokens`): the
  token budget the modal's RAG / Ask modes pack the graph neighbourhood
  to at open (`=` / `-` change it for that open, never saved);
  `Config::search_rag_budget()` resolves the fallback. Test:
  `search_rag_budget_falls_back_to_the_chats`.
- `[ui]` — shell-wide look. `overlay_background` (default `"none"`:
  overlays sit on the terminal's own background like every tab) is an
  optional `#rrggbb` fill every popup / overlay gets, for transparent
  terminals where a popup over the window behind is hard to read
  (4.0.3 turned the old `"#141620"` default off). `UiConfig::overlay_rgb()` parses
  it; `Services::new` and `!reload` hand the result to
  `kludge_tab_api::overlay::set_background`. `DEFAULT_TOML` is an
  `r##"..."##` literal because this value contains `"#`.
  `tabs` (default `DEFAULT_TABS`: `editor git http cloud notes settings
  files`) is the tab order (digits, `Tab`, the optional tab bar). `UiConfig::tab_order()` resolves it:
  names case-insensitive (`explorer` = `files`), each once, the listed
  ones first, every unlisted one appended in default order;
  `UiConfig::warnings()` (in `from_value`'s warnings) names unknown
  entries and `db` (a view in Notes now). kludge-core's `order_tabs`
  lays the built tabs out by it in `App::new_session`, skipping names
  the build has no tab for - so it is read at session start, not on
  `!reload`. Test: `ui_tabs_order_and_warnings`.
  `confirm_quit` (default `true`): `q` arms the shell's one-line quit
  confirm instead of quitting; kludge-core caches it per session and
  follows `!reload` (`sync_config`). Test:
  `ui_confirm_quit_defaults_on_and_opts_out`.
  `tab_bar` (default `false`): the old top tab bar; off, the shell draws
  a status row at the bottom instead (profile + the tab in front).
  Cached per session, follows `!reload`. Test:
  `ui_tab_bar_defaults_off_and_opts_in`.
  `markdown_viewer` (default `"mdx"`, `DEFAULT_MARKDOWN_VIEWER`): the external markdown viewer the
  Files / Notes `O` and the Editor's `:preview!` run in the user's
  terminal (`kludge_buffer::markdown::open_external` ->
  `TabAction::SuspendAndRun`); a viewer not on `PATH` falls back to the
  OS opener (`mdx not found: opened with open`), detached; empty means
  the OS opener only, and the opener form (`open -a Typora`) reaches a
  GUI app. Files and Notes get it through `config_changed` (kludge-core
  calls it once at session start), the Editor from `EditorTab::new`.
  Test: `ui_markdown_viewer_defaults_to_mdx_and_parses`.
- `[profiles]` — `active` (default `"local"`): the profile (`KEY=value`
  set) a **new** session starts on (`ProfilesConfig::starting_profile()`, lowercased - profile names are
  case-insensitive -,
  empty = `local`; the field is `Config::profiles`). Read once per
  session by `App::new_session`; each session then keeps its own
  (`App::profile_active`), so a reload doesn't move running sessions.
  The profiles are `kludge_storage::EnvStore` rows, not config. `[env]`
  is the pre-v3.11 name: `from_value` runs `migrate_env_table`, which
  moves it to `[profiles]` with the warning `[env] is deprecated:
  rename it to [profiles] (same keys)` (or drops it, warning `...
  ignored`, when `[profiles]` is also there); a direct
  `toml::from_str::<Config>` accepts it through `#[serde(alias =
  "env")]`. Not to be confused with `[profile]` (the config-overlay
  selector, below the "overlay" name in the UI).
- `[network]` — proxy / ca_bundle / timeout_ms / extra_headers for the
  CLI's HTTP calls: `kludge fetch-models` (with `[router.embeddings.
  network]` laid over it), `kludge models`, `kludge slm`'s embedder. The
  server's embedder reads only `[router.embeddings.network]`; agents read
  neither (`AgentConfig` has no network field).
- `[policy.roles.<role>]` — `RoleBinding { agent, model, confirm }`;
  parsed, read by nothing (marked so in `DEFAULT_TOML`).

## Reload

`!reload` from chat (and a CLI `config import` through the server)
calls `Services::reload_config()`: the hub re-reads the store and
re-runs `load_from`, the chat re-wires the router / agents, and tabs
get `Tab::config_changed`. Per-tab data (HTTP collections, editor
workspaces, breakpoints) live in their own KV namespaces and are NOT
touched by `!reload`.
