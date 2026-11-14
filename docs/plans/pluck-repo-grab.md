# Pluck 3.29.0: Repos, a ghgrab in Pluck

## Goal

The user's words (2026-11-13): "can you take a look and maybe see if can build a sort of ghgrab in pluck". Asked how they want to use it:

> i do like the idea of not cloning the repo and just seeing what i need quickly like it does without going through the steps of opening a broswer typing url then fiding repo and then looking for file. it has some super cool options that make life easy

[ghgrab](https://github.com/abhixdd/ghgrab) is a terminal tool for browsing a remote repository and downloading just the files or folders you pick, with no clone.

**The user chose:**
- **Getting to a repo:** a pasted or copied link, a GitHub repo search, and the PR or repo rows from 3.28.0 (not the current Ermine tab).
- **Saving:** "combination of all three": the focused Ply pane's folder, ~/Downloads, and a field that can be edited.
- **Features:** browse and grab files and folders; preview a file; copy its raw link or its contents. Release binaries were not chosen.

```text
Repos                type owner/repo, a GitHub link, or words to search GitHub
  From clipboard: rust-lang/cargo/src/cargo/core
  Recent    tokio-rs/axum · rust-lang/cargo · ...
  My repos  (clones found by 3.28.0's scan)
typed "axum"         tokio-rs/axum      Ergonomic web framework  ★ 21k · 2d
                     ...                (gh search repos, after a pause)

tokio-rs/axum @ main            type: find any file in the repo
  axum/              folder
  examples/          folder
  Cargo.toml         1.2 KB
  README.md          8.1 KB
typed "rout mod"     axum/src/routing/mod.rs
                     axum/src/routing/method_routing.rs ...
  Space marks · Enter opens/previews · Ctrl+s saves · Shift+Enter opens on GitHub
```

## Design

1. **Everything goes through `gh`,** with no new tool or token.
   - The host is resolved as in 3.28.0 (`github::resolve`: Settings › Browser, then Ermine's extras.toml, then `github.com`), and `GH_HOST` is set on every call. So the work Mac's GitHub Enterprise login works.
   - Every value is its own argument: `gh api <path>` with `owner`, `repo`, `ref` and `path` validated and percent-encoded into the path. Never a shell.
   - **Why:** the user is already logged in, and Enterprise works with no new setup. ghgrab's own token variables are not needed.

2. **The main menu gets a `Repos` row** ("browse a GitHub repo without cloning"). The name is generic, as the menu's other rows are. Other ways in:
   - **A GitHub link typed** in the main menu or Browser (repo, `tree/<ref>/<path>` or `blob/<ref>/<path>`) offers `Browse owner/repo/path in Repos` among its rows.
   - **A key on 3.28.0's PR rows and My repos rows** opens Repos there:
     - a PR opens at its head branch, read from `gh api repos/o/r/pulls/N` `head.repo.full_name` + `head.ref`, so a fork opens the fork;
     - a repo row opens at its default branch.
     - The builder picks a free key (Ctrl+g suggested) and reports it.

3. **Repos' top:**
   - **First:** a `From clipboard: …` row when the newest clip is a GitHub link on the host.
   - **Recent:** the last 10 repos browsed, remembered across runs in Pluck's state; the user can delete a row as elsewhere.
   - **My repos:** the clones from 3.28.0's scan.
   - **Typed `owner/repo`, or a link:** a direct row.
   - **Typed words (3+ characters):** after a 400 ms pause, `gh search repos <words> --json fullName,description,stargazersCount,updatedAt,isPrivate --limit 20`. An earlier search is cancelled, and typing never starts more than one. The rows show `owner/repo  description  ★ N · age`.

4. **The repo view:**
   - **Loading:** one `gh api repos/o/r` (for the default branch when no ref is given), then one `gh api repos/o/r/git/trees/<ref>?recursive=1`, cached in the daemon for 10 minutes per `repo@ref`.
   - **The listing:** like a file browser, folders first. Enter on a folder goes in, and Backspace (empty field) or Left goes up. The header shows `owner/repo @ ref /path`.
   - **Typing searches every path in the repo,** not just this folder. It uses 3.28.0's words-in-order match, ranks paths whose file name starts with the text first, and shows at most 200 rows. This is the "finding the file" step the user wants gone.
   - **A truncated tree** (GitHub's `truncated: true` on very large repos): the view falls back to one `contents` call per folder as it is opened. The whole-repo search then says it covers only folders already opened.
   - **Rows that can't be grabbed** are shown dim: submodules (`commit` entries) and symlinks (mode `120000`).

5. **Preview:** Enter on a file shows it in Pluck's existing code reading view (syntax colouring, `code` expanded).
   - **Content:** `gh api repos/o/r/contents/<path>?ref=<ref>` with `Accept: application/vnd.github.raw`.
   - **Caps:** at most 1 MB is previewed. Binary content (a NUL in the first 8 KB) shows `binary · N KB`. Git LFS pointer files show `LFS pointer · N` (the real file is not fetched).
   - Esc returns to the listing with the field and selection kept.

6. **Copy, from the listing or the preview:**
   - **The file's contents** (text, at most 1 MB) go to the clipboard, so they become a Pluck clip like any other.
   - **The raw link:** `https://raw.githubusercontent.com/o/r/<ref>/<path>` on github.com, or `https://<host>/o/r/raw/<ref>/<path>` on Enterprise.
   - **Keys:** the builder uses the copy keys Pluck already uses elsewhere (the code-hit and HTTP reply views), and reports them.
   - **Shift+Enter** opens the file's or folder's GitHub page in Ermine as a pane (Browser's `Where` path).

7. **Marking and saving:**
   - Space marks a file or folder (a folder means everything under it), and the footer counts what's marked. Ctrl+s saves what's marked, or the current row if nothing is.
   - **The save form** (the user's "combination of all three") has one field, Destination. It starts at the focused Ply pane's working directory (`ply ls --json`: the focused pane of the most recently used live session), else `~/Downloads`. Left and Right cycle through:
     - the pane's folder;
     - `~/Downloads/<repo>`;
     - the last destination used.

     The field can also be edited. Above it the form says `Save 3 files (1 folder, 41 files) · 212 KB to <dest>`.
   - **Layout:** each file keeps its path relative to the folder the user was in when marking, as ghgrab does. A single file goes straight into the destination.
   - **Existing files are never overwritten by default.** They are skipped and listed ("2 exist, skipped · Ctrl+Enter overwrites").
   - **Big saves:** more than 500 files or 100 MB asks first.
   - **Downloads** go through the same raw `contents` call, 4 at a time, with progress shown in the footer. Esc cancels; files already written stay.
   - **When done:** `Saved 41 files to <dest>`, and Enter opens the folder in the focused Ply pane's session (or Finder when there's none). The builder picks the simplest existing path and reports it.

8. **Safety, when writing:**
   - Each path from the tree is checked: no `..`, no absolute path, no NUL. The joined path must stay inside the destination after canonicalising its parent.
   - Files are created with `create_new`, unless the user chose to overwrite.
   - A symlink is never followed at the destination: a destination file that is a symlink is refused.
   - Nothing runs from the downloaded files.
   - The log has the verb, the counts, the exit codes and the times. Never a file's contents, and no repo path beyond `owner/repo`.

9. **Errors:**
   - No `gh`, or not logged in: the 3.28.0 rows.
   - 404: "not found, or no access on <host>".
   - A rate limit: 3.28.0's row.
   - A ref that doesn't exist: say so, and fall back to offering the default branch.

## Files
- `src/sources/repos.rs` (new): the top, repo search, the tree, preview, marks, the save form and the downloads.
- `src/sources/github.rs`: the `gh api` helpers (repo, tree, contents raw, pulls/N, search repos), parsing and caches.
- `src/sources/browser.rs`: the link rows, and the key on PR and repo rows.
- `src/sources/mod.rs`: the `Repos` row, and link rows in the main-menu search.
- `src/app.rs`: the preview in the code view, and the save form.
- The state file: Recent repos and the last destination.
- Test data: `gh-*-api-repo.json`, `gh-*-api-tree.json`, `gh-*-api-tree-truncated.json`, `gh-*-search-repos.json`, `gh-*-api-pull.json`.
- `CHANGELOG.md`, `README.md`, `docs/USER_GUIDE.md`, `docs/DEVELOPER.md`.

## Tests that must pass
- **Gates:**
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test`
  - `./scripts/audit.sh`
  - `cargo check --target x86_64-pc-windows-gnu`
- **Link parsing:** `https://github.com/o/r`, `/tree/main/src/x`, `/blob/v1.2/README.md`, `.git` suffixes, an Enterprise host, a link on another host (not offered), and a ref containing `/` (resolved against the branch list, or the builder documents the rule).
- **Tree:** the listing puts folders first; going in and up works; submodules and symlinks are dim and can't be marked; the truncated fallback works.
- **Whole-repo search:** `rout mod` finds `axum/src/routing/mod.rs`; file-name prefix matches rank first; at most 200 rows.
- **Preview:** text is shown in the code view; a binary file, an LFS pointer and a file over 1 MB each show their note.
- **Copy:** the contents copy only text up to 1 MB; the raw link has the right form for github.com and for an Enterprise host.
- **Save form:**
  - The default is the focused pane's cwd, from a `ply ls --json` fixture; with no pane it is `~/Downloads`.
  - Left and Right cycle the three choices.
  - The layout is relative to the folder marked in.
  - An existing file is skipped.
  - Ctrl+Enter overwrites.
  - Over 500 files asks first.
- **Safety:** tree paths with `..`, an absolute path, or a destination symlink are refused, and nothing is written outside the destination (temp dir).
- **Search:** typing under 3 characters runs nothing; a newer search cancels the older one; typing never starts more than one `gh`.
- **Cache:** reopening the same `repo@ref` within 10 minutes runs no `gh`.
- **PR key:** opens at `head.repo` and `head.ref` from the fixture, so a fork opens the fork.
- **Fakes:** all `gh` and `ply` calls are fake scripts in tests, as in 3.28.0.

## Measurement
- **Live and read-only on the home Mac** (`gh` logged in to github.com), on a public repo such as `tokio-rs/axum`: the times for the repo and tree calls, the tree's size, a whole-repo search's time in the daemon (should be under 10 ms per keystroke), a preview, and a save of one folder into a scratch directory. Then delete the scratch directory.
- **Not live:** GitHub Enterprise and private repos; the fakes cover them.
- **Hold quiet:** no `gh auth`, no writes to `~/.ermine`, no saves outside the scratch directory, no real Ply session changes (`ply ls` is read-only). Tests that isolate HOME set `XDG_RUNTIME_DIR` and `PLY_STATE_DIR`.

## Builder brief

Build Pluck 3.29.0 in `~/source/rust/clippro/pluck`, following this plan's Design 1–9.

**Read first:**
- `src/sources/github.rs` (3.28.0: `gh` lookup, host resolution, the clone scan, `classify`, the fake `gh` in its tests);
- `src/sources/browser.rs` (the jump list, PR rows, `Where`, the link and address handling);
- the code reading view and its copy keys (`src/app/preview.rs`, `src/sources/kludge/code.rs`);
- the HTTP import form (`src/sources/http/form.rs`) as a model for a form with a Left/Right-cycled field;
- `src/ply.rs` (`ply ls --json` panes and cwd).

Match the surrounding style and comment density. Header docs quote the user.

**Constraints:**
- Processes only, each value its own argument.
- Typed text never reaches a shell or an Ermine `:command`.
- The log never holds file contents, tokens or paths beyond `owner/repo`.
- Tests use fakes and temp dirs only. They never touch the real `~/.ermine`, Keychain, stores or Ply sessions.
- Spell out key names in user text.
- Bump the version to 3.29.0 and write the CHANGELOG entry.
- Run every gate in "Tests that must pass", and the live read-only checks in Measurement (report the numbers and delete the scratch directory).
- Do not commit.
- Report every departure from the plan, with its reason, and the keys you chose.

## As built (v3.29.0)
- **Gates:** all pass. 718 tests; audit clean; the Windows check passes.
- **Live on tokio-rs/axum, read-only:**
  - repo call 0.5 s; tree call 0.5 s (697 paths, 162 KB);
  - whole-repo search under 0.2 ms per keystroke (5 ms on a 100,000-path tree);
  - preview of a 27 KB file in 0.4 s;
  - a 16-file folder saved in 1.5 s; a second save skipped all 16.
  - The first save hit a race between two downloads creating the same folder at once. It was fixed and is now covered by a test.
- **Keys:**
  - Ctrl+g on a PR row opens Repos at its head.
  - Enter opens a folder or previews a file; Left, or Backspace with nothing typed, goes up.
  - Space, with nothing typed, marks; Ctrl+s saves.
  - Ctrl+c copies the text; Ctrl+p copies the raw link.
  - Shift+Enter opens the GitHub page; Ctrl+r reloads.
  - Save form: Left and Right go through the choices, Enter saves (then opens the folder in a Ply tab, or Finder), Ctrl+Enter overwrites.
- **Departures, accepted:**
  - Repos is in the Code group, with `repos`, `github` and `ghgrab` aliases. A fourth root row would make the root scroll.
  - Space marks only while nothing is typed.
  - Left from a search hit goes back to the search.
  - 3.28.0 has no repo rows, so the clones are Repos' own top rows.
  - A ref containing `/` is resolved by `matching-refs`.
  - `/pull/N` links open the PR's head.
  - A big save confirms with a second Enter.
  - Files are written `O_EXCL | O_NOFOLLOW` with mode 644; execute bits are never applied.
- **Not verified:** Enterprise, private repos, anything on screen.
