# kludge-profiles — the pure profile model

No storage, no UI: `EnvProfile { name, http, env, cookies }` (two parts
of `EnvVar { key, value, secret }`, a `Section::{Http, Env}` picks
one), the `.env` text readers / writers and the secret-key rule.
`kludge-storage` keeps the rows (`EnvStore`) and re-exports all of this,
so existing `kludge_storage::...` paths still resolve;
`kludge-tab-api`'s `profile_grid` edits it. The split exists so the
grid can live in the tab API without pulling LanceDB into every tab's
build (kludge-buffer / explorer / editor would otherwise compile after
lancedb). Deps: `serde`, `serde_json` (cookies are opaque JSON),
`regex` - all already in the tree.

- **Stored shape.** The `http` part serializes as `vars` (its name
  before the split; `http` is an accepted alias), `env` defaults empty:
  a v3.10 row loads unchanged. Don't rename the JSON key without a
  migration.
- **Semantics.** `set(s, k, v)` keeps an existing var's secret flag, a
  new key gets `is_secret_key`. `lookup` / `vars_map` = `http` over
  `env` (the HTTP tab adds `shared` below). `child_env()` = the `env`
  part in order, empty value = unset (applied by
  `kludge_tab_api::apply_env`). `same_vars` compares both parts (what
  history and "dirty" use).
- **Text.** `parse_dotenv` (markers are comments), `parse_sections(text,
  default)` (`# [http]` / `# [env]` lines switch the part; before any
  marker = `default`; `section_marker` is the matcher, case-insensitive,
  `#[env]` and `# [ ENV ]` too), `to_dotenv`, `to_sectioned_dotenv`
  (skips an empty part), `masked_dotenv(revealed)` (always both
  markers) / `replace_from_sections(parsed, masked)` for raw mode.

Tests (`cargo test -p kludge-profiles`): quotes / export / comments /
bad lines, export round-trip, masked raw round-trip across both parts,
sections round-trip and unmarked lines, `http` over `env` lookup, a
legacy `vars`-only row.
