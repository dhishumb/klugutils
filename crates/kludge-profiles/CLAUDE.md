# kludge-profiles — the pure profile model

No storage, no UI: `EnvProfile { name, http, env, cookies }` (two parts
of `EnvVar { key, value, secret }`, a `Section::{Http, Env}` picks
one), the `.env` text readers / writers and the secret-key rule.
`kludge-storage` keeps the rows (`EnvStore`) and re-exports all of this,
so existing `kludge_storage::...` paths still resolve;
`kludge-tab-api`'s `profile_grid` edits it. The split exists so the
grid can live in the tab API without pulling the store (SQLite) into
every tab's build. Deps: `serde`, `serde_json` (cookies are opaque JSON),
`regex` - all already in the tree.

- **Stored shape.** The `http` part serializes as `vars` (its name
  before the split; `http` is an accepted alias), `env` defaults empty:
  a v3.10 row loads unchanged. Don't rename the JSON key without a
  migration.
- **Semantics.** `set(s, k, v)` keeps an existing var's secret flag, a
  new key gets `is_secret_key`. `lookup` / `vars_map` = `http` over
  `env` (the HTTP tab adds `shared` below). `child_env()` = the `env`
  part in order, empty value = unset (applied by
  `kludge_tab_api::apply_env`) - **except** an empty `CLOUD_SEED_KEYS`
  key, which is left out (inherit: it is a placeholder, and unsetting
  the user's own `AWS_REGION` in every child would be a regression).
  `same_vars` compares both parts (what history and "dirty" use).
- **Placeholders** (8.2). `EnvVar::placeholder: bool` (serde default,
  skipped when false: an old row loads and saves byte for byte) marks a
  key copied, empty, from another profile where it was created
  (`EnvVar::placeholder(key, secret)`, `EnvProfile::add_placeholder`;
  `kludge-storage`'s `EnvStore::save_edit` makes them from
  `created_since(before)` - new keys per part, a rename (a new key with a
  removed key's value) excluded). A placeholder is no value:
  `EnvVar::is_unset()` (placeholder, or an empty `CLOUD_SEED_KEYS` key)
  is the one rule `child_env`, the HTTP tab's `{{KEY}}` map and its
  `entries::profile_vars` use; `lookup` / `vars_map` skip placeholders
  (the other part answers). `set` on one clears the flag whatever the
  value (`SetOutcome::Added`: it held none); `replace_from_pairs` keeps
  it while the raw line stays empty; `merge_vars` adds a copied
  placeholder only where the key is missing. `to_dotenv` writes it as
  `# KEY=` (read back: no key - the same meaning); `masked_dotenv` (raw
  mode) as `KEY=`. Tests: `an_old_row_loads_unchanged_and_writes_no_placeholder_key`,
  `a_placeholder_means_nothing_until_it_is_set`,
  `created_since_names_new_keys_but_not_renames`,
  `placeholders_export_commented_and_survive_raw_mode`.
- **Names.** `normalize_profile_name` (trim + ASCII lowercase) is the
  one rule: profile names are case-insensitive and stored lowercase.
  `template_base(name)` is the template rule (`sandbox.example`,
  `-example`, `_example`, any case -> `Some("sandbox")`): the HTTP
  importer folds a template environment into its base with it, and
  `EnvStore::fold_example_profiles` folds old template profiles.
  `EnvProfile::new` normalizes; `kludge-storage`'s `EnvStore` normalizes
  every name it is given; the profile grid's `n` / `C` forms emit
  lowercase.
- **Cloud keys.** `CLOUD_SEED_KEYS` = `AWS_REGION CLOUD_LOGIN_URL
  CLOUD_USER CLOUD_PASSWORD CLOUD_ROLE CLOUD_ACCOUNT CLOUD_LOGIN_CMD
  S3_BUCKETS DYNAMODB_TABLES` (9; no Valkey key since v3.18.x: Valkey
  connections are the Cloud tab's; `CLOUD_LOGIN_URL` since the in-crate
  Ping login). No `ADAPT_*` key since v3.30: the Adapt view discovers
  its tables by suffix, and the seven the v3.29 seed added
  (`ADAPT_PROVIDER_TABLE ADAPT_RBAC_TABLE ADAPT_INSTALL_TABLE
  ADAPT_RUNTIME_TABLE ADAPT_LIVE_PREFIX ADAPT_VALKEY ADAPT_EXTRA_TABLES`)
  are removed where empty once by `kludge-storage`'s `cloud_keys_v5`
  (`unseed_adapt_keys`); a set `ADAPT_<ROLE>_TABLE` stays an override.
  An empty seed key is a placeholder like the rest: not exported by
  `child_env` (an empty non-seed key - a leftover `ADAPT_*` one - is an
  unset, as any empty value).
  `EnvProfile::new_seeded(name)` = `new` + `ensure_cloud_keys()`, which
  adds each one missing from both parts to `env`, empty (the password
  one secret by `is_secret_key`), and returns how many;
  `ensure_keys(keys)` is the same for a subset (a later seed generation:
  `kludge-storage`'s `seed_cloud_keys` gives a store that already ran
  `cloud_keys_v1` only `CLOUD_LOGIN_URL`, once, marked `cloud_keys_v2`). The seed, the
  editors' `n` and `C` (clone: the keys it lacks), CLI-created profiles
  and Bruno-created ones use it.
- **Masking.** `is_masked_var(key, value, secret)` is the one "hide
  this value" rule (flagged or `is_secret_key`, an empty value hiding
  nothing); `EnvVar::is_masked` calls it, and so does
  `kludge_storage::mask_value` for any `{key, value}` JSON object
  (`kludge db rows` / `get`, the DB view). `is_secret_key("Authorization")`
  is false.
- **Text.** `parse_dotenv` (markers are comments), `parse_sections(text,
  default)` (`# [http]` / `# [env]` lines switch the part; before any
  marker = `default`; `section_marker` is the matcher, case-insensitive,
  `#[env]` and `# [ ENV ]` too), `to_dotenv`, `to_sectioned_dotenv`
  (skips an empty part), `masked_dotenv(revealed)` (always both
  markers) / `replace_from_sections(parsed, masked)` for raw mode.

Tests for names and the cloud keys live in `kludge-storage`
(`names_are_case_insensitive`, `prepare_merges_profiles_that_differ_only_by_case`,
`cloud_keys_are_seeded_and_added_once`,
`the_adapt_keys_reach_profiles_seeded_before_them`).

Tests (`cargo test -p kludge-profiles`): quotes / export / comments /
bad lines, export round-trip, masked raw round-trip across both parts,
sections round-trip and unmarked lines, `http` over `env` lookup, a
legacy `vars`-only row.
