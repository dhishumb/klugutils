# Pluck 3.25.3 / 3.26.0: compact views, tuck kept, Jira keys and people, HTTP export, flows

Agreed with the user 2026-11-12 ("Start everything"). Answers: Jira in
**both** the Browser and Run › Stories; export as **Postman v2.1 and
curl**.

## Goal

The user's words:

> "the pane that opens for response is really large. i think it might be
> too large for most things that require pluck. code search yes but rest
> of them its too much."

> "the tuck away works great but when i bring it back its a new start i
> have lost what i was tucking away."

> "jira needs a little more help our tickets have format like
> PR....-21... the text and number with a - in the middle. i also want to
> pull up stories by userid."

> "now that i have an import i need export :)"

> "i have a collection to run workflows. the endpoints are two
> excuteFlow/{{flowid}} and previewFlowid{{flowid}}. i need a way to
> persist something like name of flow/ flowid, requestbody and headers.
> ... selecting each of them would give me a list of flow names that i
> have selected. selecting whatever would replace my FLOW_ID variable and
> requestbody and append headers to token which comes from presets.
> uploading a curl to this collection would just create entries for
> flowname and not add anymore endpoints to collections."

## Design

### 1. Reading views open compact (Pluck 3.25.3)
Only code search opens expanded by default. A reading view's kind
(`reading_kind`) defaults to compact unless it is `code`, so `ask`,
`run`, `json`, `text`, `detail` and `edit` all open compact.

Ctrl+Shift+m still switches the open view and remembers the choice for
its kind (`viewer_expand`). A kind the user already set keeps the user's
setting.

Reason: 3.22.0 expanded every reading view, but most Pluck answers are
a few lines.

### 2. Tuck is a slot, not a hidden panel (Pluck 3.25.3)
- **Ctrl+Shift+h toggles.** In the panel it tucks the panel away. While
  something is tucked, Ctrl+Shift+h is also a **global** hotkey that
  brings the panel back exactly as it was: the view, a run and its
  output, the search and the highlight.
- **Registered only while something is tucked**, so other apps keep
  Ctrl+Shift+h the rest of the time. That is why the Settings example
  moved to Ctrl+Shift+u in 3.22.1.
- **Ctrl+Shift+v still brings it back** as today.
- **Other hotkeys (the launcher, Browser, HTTP …) open their own view.**
  The tucked view is set aside, not lost. Closing that other view (Esc)
  leaves the tucked one waiting, and Ctrl+Shift+h brings it back.
- **The footer** of any view shows `Ctrl+Shift+h back to <what is
  tucked>` while something is tucked.
- **Today's bug:** the tucked state was one hidden panel. Any show path
  other than Ctrl+Shift+v (`Event::Toggle`, `tucked_rows`) went through
  `enter_view` and replaced it.

### 3. Jira keys and people (Pluck 3.26.0 with Issei 3.1.0)
A key is `[A-Za-z][A-Za-z0-9_]*-[0-9]+`, any case, written upper case
(`proj-2134` becomes `PROJ-2134`). A person is `@<userid>`, and `@me` means
the signed-in user.

- **Browser:** a Jira address in Settings › Browser. Its default is
  Issei's `jira-url` when that is set, read once. When a key is typed,
  `Open PROJ-2134 in Jira` (`<jira>/browse/PROJ-2134`) is the first
  row. `@userid` gives `Jira: assigned to userid`
  (`<jira>/issues/?jql=` + `assignee = "userid" ORDER BY updated DESC`,
  URL-encoded). Both rows use the usual Enter, Shift+Enter and
  Ctrl+Enter.
- **Run › Stories:** typing a key offers `Add story PROJ-2134` (`issei
  story add PROJ-2134`). `@userid` lists that person's open Jira issues
  (`issei story find @userid --json`); Enter adds one, and an issue
  already stored says so and opens it.

### 4. Export (Kludge 8.1.0, Pluck 3.26.0)
`kludge http export <collection> --format postman|curl --out <path>`.
Secrets never leave: values stay `{{KEY}}`, a secret variable is
exported without a value, and auth stays as the preset's name. Pluck's
HTTP top gains "Export a collection…": pick the collection, then
Postman or curl. The file goes to `~/Downloads` with a free name, and
Pluck copies its path to the clipboard.

### 5. Flows: named entries on a collection (Kludge 8.1.0, Pluck 3.26.0)
An entry has a name, vars (`FLOW_ID=…`), a body, and extra headers.
It is kept beside the collection, not as a request.

- **Which requests list a collection's entries:** every request whose
  URL uses a var the entries set. So `executeFlow/{{FLOW_ID}}` and
  `previewFlow/{{FLOW_ID}}` show the same list.
- **Sending with an entry:**
  - vars: the entry's vars beat the profile's, and `--var` beats both;
  - body: the entry's body replaces the saved one when it has a body;
  - headers: the entry's headers are added, or replace a header of the
    same name;
  - auth: still the request's preset. The entry never carries
    Authorization or Cookie.
- **A curl imported into a collection** is first matched against the
  collection's requests. A literal segment must be equal, and a
  `{{VAR}}` segment (or query value) captures. On a match it becomes
  an entry:
  - the captured vars;
  - the body;
  - the headers, minus Authorization, Cookie, Host and Content-Length,
    and minus any header equal to the request's or collection's own.

  No request is added. With no match it is a new request, as today.
- **In Pluck:** Collections › flows › executeFlow lists the entries.
  Enter sends with one, and Shift+Enter opens Edit and send already
  filled. A top row `As saved` sends without one. Import a curl… into
  such a collection asks for the flow name and says `added flow <name>
  to executeFlow`.

## Contracts asked of the other sessions

### Kludge 8.1.0
1. **`kludge http export <collection> [--format postman|curl] [--out <path> | -] [--force] [--profile p] [--json]`**
   - **postman:** Postman Collection v2.1.
     - Folders become item groups.
     - URL, headers and body are as saved, `{{KEY}}` unresolved.
     - Auth by preset becomes Postman `bearer` with token `{{<PRESET>_TOKEN}}`.
     - The profile's non-secret vars become collection `variable`s with values, and secret ones are names only.
     - A request's entries become Postman `response` examples whose `originalRequest` carries the entry. Import reads them back as entries.
   - **curl:** a POSIX `sh` script, one commented curl per request in
     tree order. `{{KEY}}` becomes `${KEY}`. A header comment lists the
     variables needed, and auth is `Authorization: Bearer ${<PRESET>_TOKEN}`.
     No secret value ever.
   - **`--out`:**
     - It never overwrites without `--force`; exit 1 `exists`.
     - The file is 0644 and holds no secrets.
     - `-` means stdout.
   - **`--json`:** `{collection, format, path, requests, folders, entries, vars, secrets_omitted: [names]}`.
   - **Exit:** 0 ok, 1 not found or exists, 2 usage.
2. **Entries** (naming is Kludge's call; Pluck reads the JSON):
   - **`kludge http entries <collection | path> [--json] [--reveal]`:** given a
     request path, the entries that apply to it; given a collection, all of them.
     `[{name, vars:{K:V}, body: string|null, body_kind, headers:{Name:value}, saved_at}]`.
     Header values are masked unless `--reveal`.
   - **`kludge http send <path> --entry <name> [--edit -] ...` and
     `show <path> --entry <name>`:** the order is entry, then `--var`,
     then `--edit`. Exit 1 when the entry is not found.
   - **`kludge http import --curl <cmd>|- --collection <c> [--entry <name>] [--replace] [--dry-run] --json`:**
     the matching rule from Design 5.
     - JSON: `{"kind":"entry"|"request", collection, matched: <path>|null, entry: <name>|null, vars:{...}, headers:[names], dropped:[names], created: bool, updated: bool}`.
     - An existing name needs `--replace`; otherwise exit 1 `entry exists`.
     - Without `--entry` the name is the first captured value.
   - **`kludge http entries delete <collection> <name> [--json]`.**
   - **Storage:** entries are kept in the encrypted store like provider
     entries, never in a linked Bruno folder.
   - **The HTTP tab:** shows and edits them (the design is Kludge's call).
   - **Protocol:** bump the version and note it in the changelog.

### Issei 3.1.0
- **`issei story find <query> [--all] [--json]`.**
  - `<query>` is one of:
    - a key in any case (`proj-2134`);
    - an issue URL;
    - `@userid`, the assignee: the username on Server/DC, the email or
      account id on Cloud, resolved by Issei;
    - `@me`.
  - Open issues only (`statusCategory != Done`); `--all` includes done.
  - At most 50, newest updated first.
  - JSON: `[{key, summary, status, type, assignee, updated, url, stored: bool}]`.
  - Nothing is stored.
  - Exit codes:
    - 3: no Jira token, or 401/403;
    - 1: not found;
    - 2: usage.
- **`issei story add`** accepts a lower-case key and stores it upper case.

## Files (Pluck)
- 3.25.3:
  - `src/app.rs`: `expanded`, tuck, footer.
  - `src/main.rs` and `src/platform.rs`: the global hotkey while tucked.
  - `src/config.rs`.
  - USER_GUIDE, CHANGELOG.
- 3.26.0:
  - `src/sources/browser.rs`, plus the Jira address in `src/config.rs` and `src/settings.rs`.
  - `src/sources/issei/{mod,parse}.rs`.
  - `src/sources/http/{mod,link,edit}.rs` and a new `src/sources/http/export.rs`.
  - testdata fixtures `kludge-8.1-spec-*` and `issei-3.1-spec-*`.

## Tests that must pass
3.25.3:
1. A fresh config opens `json`, `run`, `text`, `detail`, `ask` and `edit` compact, and `code` expanded. A kind set by the user keeps its value.
2. Tuck, then the launcher hotkey: the launcher opens, and Ctrl+Shift+h brings back the tucked view with its run output, search and highlight.
3. The global Ctrl+Shift+h is registered only while something is tucked, and is unregistered once the panel is brought back or the tucked run is closed.
4. Ctrl+Shift+v still brings the tucked panel back.
5. The footer says `Ctrl+Shift+h back to …` only while something is tucked.

3.26.0:
1. Typing a key in any case puts `Open PROJ-2134 in Jira` first, with the URL as its own argument. `@userid` builds the encoded JQL URL. Without a Jira address, neither row appears.
2. In Stories, a typed key gives `Add story PROJ-2134`, and `@userid` gives the `story find` rows. Exit 3 says to set the Jira token, in Settings › Issei.
3. Export runs `http export <c> --format … --out <free name in Downloads> --json`, never `--force`, and copies the path.
4. An entry row sends `http send <path> --entry <name>`. Shift+Enter opens Edit and send filled from `entries --json`. `As saved` sends without one.
5. A curl import whose JSON says `kind: entry` says `added flow <name> to <request>`.

## Measurement
- Seen on the real screen: an HTTP reply opens compact.
- Tuck → launcher → Esc → Ctrl+Shift+h returns the run.
- Ctrl+Shift+h works in other apps while nothing is tucked.
- The flows collection on the work Mac.

## Builder brief (3.25.3)
See Design 1-2 and the 3.25.3 tests; the rules are as for 3.23.0.

## Kludge 8.1.0 as pinned by Kludge (2026-11-12, its plan docs/plans/http-export-and-entries.md, 70213c4)
- **Export:**
  - `--format` defaults to postman, and `--out` defaults to `-`.
  - `--json` needs `--out <path>`; with stdout it exits 2.
  - An existing path without `--force` exits 1: `kludge: http export: <path> exists (--force overwrites)`.
  - JSON: `{collection, format, path (absolute), requests, folders, entries, vars:[names], secrets_omitted:[names]}`, with both lists sorted and unique.
  - How secrets are written: a preset P becomes `{{P_TOKEN}}`; literal credentials become `{{KLUDGE_TOKEN}}`, `{{KLUDGE_PASSWORD}}` and the like; a secret header, query value or body field becomes `{{NAME}}`; a secret var gets an empty value. All of them are listed in `secrets_omitted`.
  - Postman: each entry becomes a `response` example (`code` 0, `"_kludge": {"entry", "vars"}`).
  - curl: `# Needs: A B C`, `set -eu`, `# folder/name`, then one block per entry.
- **An entry row:** `{name, collection, request:<path>|null, vars, body|null, body_kind|null, headers, saved_at:<unix s>, masked: bool}`.
  - Masking follows Kludge's secret rules, not every header; `********` unless `--reveal`.
  - An entry applies to a request whose path or query uses one of its vars, and to its own `request`.
- **`http entries <collection|path>`:**
  - A path is tried first, then a collection.
  - Unknown exits 1; none is `[]` with exit 0.
- **`entries delete`:**
  - It returns `{collection, entry, deleted:true}`.
  - A missing entry exits 1.
- **`--entry`:**
  - Vars resolve as profile/collection, then entry, then `--var`, then `--edit`.
  - Headers replace by name (any case).
  - Unknown, or not applicable, exits 1; with `--provider` it exits 2.
  - `show --json` adds `"entry"`.
- **Names:** 1-80 characters, unique per collection, ignoring case.
- **Curl import match:**
  - The method must be the same.
  - Segments are compared from the right; `{{BASE}}` absorbs the origin.
  - The most literal segments wins, and a tie exits 1.
  - The entry body is null when it equals the saved body.
  - The name is `--entry`, else the first captured value; no captures and no `--entry` exits 2.
  - **`--entry` with no match exits 1**: `the curl matches no request of <c>`. `--name` forces a request import.
  - A taken name exits 1: ``entry `x` exists in <c> (--replace overwrites)``.
  - JSON: `{"kind":"entry"|"request", collection, matched, entry, vars, headers, dropped, created, updated}`, plus the existing request-import fields.
- **Protocol:** 22 → 23.

**Pluck's curl import (3.26.0), because `--entry` must not be passed blindly:**
1. Run `import --curl - --collection c --dry-run --json` without `--entry`.
2. On `kind: entry`, ask for the flow name, prefilled with the `entry` value. Then run it again with `--entry <name>`; on "exists", offer replace (`--replace`).
3. On `kind: request`, import as today.

**Export from Pluck:** always `--out <free path in ~/Downloads> --json`, never `--force`.
- **Dry run (Kludge plan db28e36):**
  - A match gives `kind: "entry"`, with `entry` set to the first captured value, and exits 0.
  - A match that captures nothing gives `entry: null` and still exits 0. Pluck then asks for a name with an empty field, and the real run needs `--entry`.
  - The dry run never checks whether the name is taken. "entry exists" comes only on the real run, and that is where Pluck offers `--replace`.

## Issei 3.1.0 as shipped (tag v3.1.0, 68c1f2b; not yet installed)
- **`issei story find <query> [--all] [--json]`:**
  - **Query:** a key in any case, a URL, `@<userid>` or `@me`. Issei resolves a user per Server/DC or Cloud; an ambiguous one is not found, and the message says how many matched.
  - **Searches:** open issues only, `--all` for done, newest first, at most 50.
  - **A key or URL:** returns that issue whatever its status.
  - **JSON:** `[{key, summary, status|null, type|null, assignee (display name)|null, updated (RFC 3339 UTC or raw)|null, url, stored}]`.
  - **Exit 0:** `[]` for a known user with no issues.
  - **Exit 3:** no Jira URL, no token, or 401/403.
  - **Exit 1:** not found (404, an unknown user, a JQL 400) or any other failure.
  - **Exit 2:** usage.
  - **On error:** stdout is empty and stderr has `issei: …`.
  - **Story API with no Jira:** a key query still works with `assignee`/`updated` null, but `@` searches need Jira.
- **`story add pay-12`** stores PAY-12.
- **The Jira address default:** `issei settings get jira-url --json` gives `{key, label, kind, secret:false, value}`.
  - `value` is "" when unset.
  - It opens the store with the Keychain read set to no interaction, so exit 1 means "no default".
  - Read it once, off the UI thread.
- **No `token show` verb.** Issei 3.1.0 also moves to rusqlite 0.42 / SQLCipher 4.20.0 (RUSTSEC-2026-0502); the store's form is unchanged.

## Kludge 8.1.0 as shipped (tag v8.1.0, f0d8783, protocol 23), checked against Pluck 3.26.0
1. **Entry `body_kind`** uses the plan's names, while `send --edit` keeps `raw` and `graph_q_l`. Pluck fills Edit and send from `http show --entry --json`, which uses the `--edit` names, and never feeds an entry's `body_kind` to `--edit`. No change.
2. **The dry run with no match** (`kind: request`) keeps the old `headers` objects. Pluck 3.26.0 already accepts both shapes. No change.
3. **`dropped`** may also name an implied Content-Type. It is shown as a list. No change.
4. **Exit 2 for `--entry` with `--name`.** Pluck's `flow_args` never passes `--name`. No change.
5. **curl export's `vars` and `secrets_omitted`** use the names as written for sh. They are shown as given. No change.
6. **Error prefixes:**
   - `says_exists` matches `… exists (--force overwrites)`.
   - `entry_taken` matches ``entry `x` exists in … --replace``.
   No change.
- **To check live after installing:** `http entries <c> --json` on a real collection, an export to a scratch path, and a dry-run curl import against the flows collection on the work Mac.

## Pluck 3.27.0 (2026-11-12): typed bookmarks, Hurl export
- **The user asked:**
  - "we have exports as postman, curl. can we also do hurl exports";
  - "for ermine. can we also get bookmarks to show". Asked what they meant, they chose "typing finds bookmarks".
- **Bookmarks:**
  - Browser's top lists matching bookmarks (at most 5, then `N more in Bookmarks`); the main-menu search lists at most 3.
  - Loaded at most once per panel show, only while Ermine runs.
- **Hurl:** Kludge 8.2.0 adds `http export --format hurl`, alongside its other changes (`<leader> <leader> q`, profile keys copied to every profile, editor scroll speed). Kludge's session installs 8.2.0 itself.
  - The file: `{{KEY}}` kept, a `# Variables: hurl --variable … --secret …` header, and entries as `[Options] variable:`.
  - Same `--json` result, with `format: "hurl"`. Pluck gates the Hurl choice on ≥ 8.2.0.
- **Next install order:** Kludge 8.2.0 (by its session), Issei 3.1.0, Pluck 3.27.0 (released v3.27.0; Hurl waits for Kludge 8.2.0).

## Kludge 8.2.0 as shipped (tag v8.2.0, 0d5817b, protocol 23), checked against Pluck
- **Hurl export:** the same flags, exit codes and JSON, with `format: "hurl"`.
  - Entry vars are renamed `<VAR>_<entry>`, because Hurl's `[Options]` variables carry over to later requests.
  - Anything Hurl can't express becomes a `# warning:` comment, and WebSocket requests are left out.
  - Pluck 3.27.0 needs no change.
- **Profiles:**
  - A new key is added empty to every other profile, and `profile show --json` gains `"placeholder": true` on those keys.
  - Pluck 3.27.1 shows such a key as `not set (placeholder)` instead of an empty value.
- **Code search** leaves out a root until its first index run finishes. No CLI change.
- **Kludge 8.2.1**, which only changes how its language servers are scheduled, follows. Kludge's session installs it.
- **Install order:** Kludge 8.2.x (by its session, or with the others), Issei 3.1.0, Pluck 3.27.1.

## Kludge 8.3.0 (tag v8.3.0, 5a6b917, protocol 24), checked against Pluck
- **Protocol 24** (only `KgIndexStats` grew). Pluck only runs the `kludge` CLI and never opens Kludge's socket, so the protocol doesn't touch it.
- **`kg index --json`** gains `files_walked`, `files_same_content` and `skipped {…}`. Pluck runs `kg index --all` / `kg index <root>` without `--json` and shows the text, so the new `kept out: …` line just appears in that output.
- **The index leaves out more** (lock files, minified and generated files, vendored code, build output). `kg search` and `ask` return fewer junk hits, and Pluck's parsing is unchanged. `kg roots` grows as Editor opens repos; Pluck reads it as before.
- **Pluck needs no change.** Kludge's session installs 8.3.0 itself.
