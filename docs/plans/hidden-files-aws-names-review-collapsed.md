# Three small fixes: the Files hidden toggle, `[aws]` from names only, the review opens one file at a time

Owner report (2026-10-12):

1. "On explorer, how do I see hidden files and folders? Given the
   keybinds it's just so hard to find."
2. "For cloud, auto discovery is disabled for everything, so that
   option should not exist. Similar to S3 and Dynamo, we would need to
   give comma-delimited names."
3. "On GitHub, when the diff view is opened, all files are loaded
   despite having a selector on the left, so reading the difference is
   tough."

## 1. Files: the hidden toggle is `.`; make it findable

Today `.` toggles `show_hidden` (`crates/kludge-tab-explorer/src/lib.rs:2017`)
with no status message; the Here row is the second to last of
`FILES_LIST_HERE` (`:3418`), it is absent from `hints()` (`:1703`), and
nothing on screen says whether hidden entries are shown.

- Toggling sets the status line: `hidden files: shown` / `hidden files:
  hidden` (`set_status`, `StatusKind::Info`, as `s` does for sort).
- The current-directory pane's title gets ` +hidden` after the path
  while `show_hidden` is on (find the title at `:2441`; ASCII).
- Move the `.` Here row up to sit right after `f` filter / `s` sort,
  short `hidden (.)`, full "Show / hide dotfiles and dot-directories
  (hidden files)"; add `(".", "hidden")` to `hints()` after `("s/S",
  "sort/reverse")` and to `hint_row` if it has a separate list. The `?`
  fuzzy search then finds it under "hidden", "dot", "files".
- `docs/guides/files.md` and `crates/kludge-tab-explorer/CLAUDE.md`:
  the row text and the title marker.
- Tests: `dot_toggles_hidden_with_a_status_and_title_marker` (a temp
  dir with `.secret`; `.` -> the entry is listed, the status says
  shown, the title has ` +hidden`; `.` again -> gone, both cleared).
  The existing sort test (`:3796`) shows the status assertion pattern.

## 2. Cloud: no ElastiCache discovery; `[aws]` is `ELASTICACHE_CACHES`

(Rewritten mid-build: the owner's accounts never allow
`elasticache:Describe*`, so discovery is removed, not gated.)

- Removed: `elasticache::discover`, the Query API client and parsers,
  the hub's `AwsLists` / `AwsListed` and the `cloud/valkey_aws` cache
  (cleared once on the first connection read), the IAM-user pick
  prompt, the discovered read-only rows, `ELASTICACHE_ENDPOINT`, the
  `elasticache` line of `kludge cloud check`.
- Kept: `CacheEntry` (`[name=]host[:port]`, comma or newline
  separated), `profile_caches` (own + `shared`), `merge`, `to_conn`,
  the `aws:<name>` ids, the one-time `convert_aws_rows`.
- The `[aws]` section = the profile's and `shared`'s entries; header
  `[aws]  N` or `[aws]  none` (the pane is 24 cells; the no-connection
  screen and `?` name the key and the format). `Enter` signs the IAM
  token as `VALKEY_USER` (own, then `shared`) and says so when neither
  is set. `R` re-reads the profile; `n` adds a manual connection.
- Tests: `the_aws_section_lists_the_profile_names_and_makes_no_requests`,
  `no_names_shows_the_hint`, the merge / conversion tests kept.

## 3. Git review: open with only the selected file expanded

Today every `Section` starts `collapsed: false`
(`crates/kludge-tab-git/src/review/model.rs:556`), so the diff column is
every file end to end; the list on the left only jumps. Fetching is
already lazy (`opening_queues_only_the_selection_and_neighbours`), so
this is about what is shown, not what is loaded.

- On open, every section is collapsed except the one the list cursor
  starts on (the first file, or the file the review was opened on:
  `Enter` on a Status file opens the review on that file - keep that).
  The diff column then shows that file's header and rows, with the
  other files' `[+] path  +a -d` headers above and below it.
- Jumping to a file expands it: `Enter` / `l` / `Right` on the list
  (`mod.rs:1164`), `]f` / `[f`, `m` (next unviewed). The file left
  behind stays as it is (the user can `zc` it, or `zM`). `J` / `K`
  keep skipping collapsed files. `c` on the list and `za` / `zc` / `zo`
  / `zM` / `zR` are unchanged.
- `R` (re-list) keeps the fold state of files that are still there
  (by path) and collapses new ones.
- Docs: `crates/kludge-tab-git/CLAUDE.md` review section ("Right: every
  file as a section ..." -> collapsed except the current; the jump
  rule), the keys table rows for `Enter`/`l`, `]f`/`[f`, `m`;
  `docs/guides/git.md` the review part.
- Tests: `the_review_opens_with_only_the_selected_file_expanded` (three
  files; after open the doc's rows are file 1's header + rows and the
  `[+]` headers of 2 and 3; the rendered diff column shows no row of
  file 2), `jumping_to_a_file_expands_it` (`j` `Enter` on the list ->
  file 2 expanded, file 1 still expanded; `]f` -> file 3 expanded),
  `zr_still_expands_all`. Existing review tests that assumed everything
  expanded get `zR` after open or assert the new shape, whichever the
  test is about; keep the change in those tests minimal and say which
  ones.

## Gate

`cargo test --workspace --no-fail-fast` (exit code), `cargo build -p
kludge-core`, `cargo check --no-default-features -p kludge-core --tests`.
The glyph guard renders the Files tab, the Cloud tab and the Git review
(`git:review-*` screens): everything drawn stays ASCII (` +hidden`,
`ELASTICACHE_CACHES`, `[+]`).

`CHANGELOG.md` `[Unreleased]`: `### Changed` for 2 and 3, `### Fixed`
for 1 (the session makes the version header).

## Builder brief

Implement the three parts above in the main tree; do not commit. No
new dependencies. Keep `render` pure. Never run `kludge` against the
owner's running server. Do not reformat untouched code. Report: the
files touched, the new tests by name, which existing tests changed and
how, the gate's three exit codes, and anything in the design that did
not survive contact with the code (and what was done instead).
