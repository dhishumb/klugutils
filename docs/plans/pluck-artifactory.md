# Pluck: Artifactory source (3.15.0)

## Goal

"one more entry called artifactory. the idea is to go to artifactory with
a userid/password. look in the trash can. have all items under a certain
alias (xxx-xxxxxxx-<package name>) be listed. it will have a tar gz and
whl. pressing a key restores them." (the user, 2026-11-05). Their answers
to two questions:

- Credentials: "maybe have them saved in the sqlite db with an option to
  update". Pluck has no SQLite, so they go where Pluck keeps its other
  data: an encrypted file under `~/.pluck`, with an **Update
  credentials** row.
- Restore: "you will list all the versions deleted. then i will select
  the version to restore and you will restore just that one". So a
  version is restored with its `.tar.gz` and `.whl` together, and only
  that version.

Pluck gets an **Artifactory** entry, the last of the launcher's (after
Issei; the transient `pluck menu` entry stays after it). Version becomes
3.15.0.

## Facts (JFrog's REST API reference, read 2026-11-05)

No real Artifactory was contacted; these are from the docs, and the
tests run against a fake built to them.

- **Restore** ([Restore Item from Trash Can][restore]): `POST
  /artifactory/api/trash/restore/{fromPath}?to={toPath}`, `fromPath`
  relative to the trash can (the sample is `npm-local?to=npm-local2`).
  Answers `202 Successfully restored trash items` (older instances 200);
  `400` "Permission Denied" when the user may not (admin, project admin
  or Manage permission needed); `401`; `404` when the item is not in the
  trash can. `409` is not documented. Artifactory Pro, since 4.4.3.
  Basic auth or a Bearer token.
- **Trash can repo and properties.** The repo is `auto-trashcan`
  ([listing the trash can][list-kb]: the File List call or AQL with
  that repo name). Artifactory's `TrashService` ([source mirror][trash])
  names the properties of a trashed item: `trash.time`,
  `trash.deletedBy`, `trash.originalRepository`,
  `trash.originalRepositoryType`, `trash.originalPath`,
  `trash.restoredTime`; a file is copied into the trash can, and
  `restore(repoPath, restoreRepo, restorePath)` takes a file or a
  folder, `restorePath` "can be a file for renaming or a folder".
  `trash.time` is Unix milliseconds on 6.20 and later ([a reimplementation's
  notes][weave]); ISO 8601 is read too. Trash can contents are filtered by
  the user's permissions ([Trash Can][trash-doc]).
- **AQL** ([AQL][aql]): `POST /artifactory/api/search/aql`,
  `Content-Type: text/plain`, the query as the body, authentication
  required. "Non-admin users can only query the `items` domain and must
  include `repo`, `path`, and `name` in the output." Results come back as
  `{"results": [...], "range": {...}}`; `.include` naming item fields
  replaces the defaults, property fields add to them ([output][aql-out]).
  `$match`'s wildcards and its case rule are not stated on those pages;
  `*` and `?` are taken as wildcards and case as unknown.
- **File List** ([File List][filelist]): `GET
  /artifactory/api/storage/{repoKey}/{path}?list[&deep=1][&depth=N]
  [&listFolders=0|1]`, `{"uri", "created", "files": [{"uri", "size",
  "lastModified", "folder", "sha1"}]}`, a folder's size -1.
- **Item properties** ([Get Item Properties][props]): `GET
  /artifactory/api/storage/{repoKey}/{itemPath}?properties[=x[,y]]`,
  `{"uri", "properties": {"name": ["value", ...]}}`.
- **Ping and version**: `GET api/system/ping` answers `OK`
  ([health check][ping]); `GET api/system/version` answers `{"version",
  "revision", "addons", "license"}` and a bad login gets 401.
- **curl** (`/usr/bin/curl` 8.7.1 here, measured against a local
  server): a config on stdin (`-K -`) carries `url`, `request`, `user`,
  `header`, `data-binary`; `user = "user1:fake-\"pass"` is sent as that
  Basic header; with `fail-with-body` an HTTP error exits 22 and still
  writes the body and the `write-out` status; a refused connection exits
  7 with `curl: (7) Failed to connect …` on stderr and status `000`.

[restore]: https://docs.jfrog.com/artifactory/reference/restoreitemfromtrashcan
[list-kb]: https://jfrog.com/help/r/how-to-use-rest-api-to-list-items-in-the-trash-can/how-to-use-rest-api-to-list-items-in-the-trash-can
[trash]: https://github.com/iryndin/artifactory/blob/master/base/common/src/main/java/org/artifactory/repo/trash/TrashService.java
[weave]: https://github.com/weaveplatform/artifactweave/issues/477
[trash-doc]: https://docs.jfrog.com/artifactory/docs/trash-can
[aql]: https://docs.jfrog.com/artifactory/docs/artifactory-query-language
[aql-out]: https://docs.jfrog.com/artifactory/docs/aql-query-output.md
[filelist]: https://jfrog.com/help/r/jfrog-rest-apis/file-list
[props]: https://jfrog.com/help/r/jfrog-rest-apis/get-item-properties
[ping]: https://jfrog.com/help/r/artifactory-how-to-use-artifactory-health-check/system-health-ping

## Design

### Shape

```text
Artifactory
  <package>            n deleted versions · newest deleted <UTC> (<ago>)
    <version>          tar.gz · whl · deleted <UTC> by <user> · from <repo>
                       Enter: each file's original path, size, deleted time
                       Ctrl+Enter twice within 3 s: restore this version only
  Update credentials   user •••••••• · the user ID, then the password
  Test connection      ping, the login, the trash can, AQL
  Refresh              read the trash can again · listed N s ago via AQL
  Help                 what this does, the config keys
```

Missing config: `Set the URL and alias in Settings` first (`Enter` opens
Settings), naming what is missing. No login: `Set credentials` first
(`Enter: set credentials`), and nothing is asked of the server.

### Decisions

1. **curl, not an HTTP crate.** `/usr/bin/curl` through
   `command::stream_input`, the whole config on stdin, so the login never
   reaches argv or `ps`; no TLS stack joins the build; the Windows check
   is unchanged (the source is off there: `detect` is macOS only).
   `stream_input`, not `run_input`, because exit 22 must keep the body.
   `proto = "=http,https"`, no redirect followed (the login is never sent
   on), `connect-timeout` 10 s, `max-time` 60 s.
2. **The login file.** `~/.pluck/artifactory.json`: `{"user",
   "password"}` encrypted with `crypto` (the `HRDR1` format) and written
   with `atomic_write` (0600). Read on the worker thread per call, never
   kept in the source; a file that does not decrypt says so on the
   `Set credentials` row. The password may be an API key or an identity
   token (Basic auth takes either). `Debug` prints neither.
3. **Editing it** uses the panel's key modes (`KeyEditor`): `Enter` on
   Update credentials gives `Mode::KeyValue` for the user ID (plain),
   `Enter` gives it again for the password (dots, `Ctrl+e` shows it).
   Empty keeps what is saved. `secret_fixed` (a new `KeyEditor` method,
   default false) drops `Ctrl+s` from the footer and the keys. The user
   ID is kept only until the password is typed; Esc or hiding drops it.
4. **Listing**: AQL over `auto-trashcan`, files only, a `$or` of the
   alias's `$match` patterns (each `-`, `_`, `.` a `?`, as normalised and
   in capitals), including repo, path and name (a non-admin's must) and
   `property.*`. A 4xx but 401, or a 5xx: the File List of the trash can
   (`?list&deep=1&listFolders=0`), the alias's files kept, then each
   one's `?properties` (at most 300 calls; past that, or on a failure,
   its `lastModified` stands for when). 401 is an error, not a fallback.
5. **Matching**: names as PEP 503 normalises them (lowercase, each run
   of `-`, `_`, `.` one `-`), so the alias `xxx-xxxxxxx-` matches
   `xxx_xxxxxxx_pkg-1.2.3-py3-none-any.whl` and `XXX.Xxxxxxx-Pkg-1.2.3.tar.gz`.
   Only `.tar.gz` and `.whl` are kept; others under the alias are
   counted on the Refresh row. Versions as PEP 440 reads them: the
   sdist's is the first dash field from which the rest parses, the
   wheel's its second field, both normalised (`1.0-1` is `1.0.post1`).
6. **A version** is (normalised name, normalised version, repo): the
   same version deleted from two repos is two rows, each restored to
   its own repo. Sorted by deletion, newest first; packages by their
   newest deletion.
7. **Restore** is per file, sdist first: a `GET api/storage/<repo>/<path>`
   first (200: left as it is, `already exists`; never restored over),
   then `POST api/trash/restore/<trash path>?to=<repo>/<path>`. 2xx
   restored, 404 already gone from the trash can, 409 already exists,
   400 or 403 not allowed (Manage permission or admin), anything else
   its status and message. Paths are percent-encoded but `/`, so a local
   version's `+` is not read as a space in the query.
8. **Press twice**: `Ctrl+Enter` on a version (its row or its detail)
   arms `Armed` for that package, version and repo; a second press
   within 3 s restores. Another version's press, or 3 s, starts over.
9. **After a restore** the footer says how each file went (`restored
   tar.gz · whl to pypi-local`, `1 of 2 restored · <file>: … already
   exists: left as it is`, `nothing restored · <file>: already gone from
   the trash can`), the row's tag keeps `restored`, `1 of 2 restored` or
   `not restored`, the detail lists each file's outcome, and the trash
   can is read again. A restore's result is taken whatever happened
   since (a config change bumps the epoch for listings only).
10. **Stable rows**: a package's child index is its place in `order`,
    which only grows, so a path into a package still names it after the
    package is restored away (`nothing of it is left in the trash can`);
    a version's row id is its `Key`'s number, so a detail survives a
    listing read again.
11. **Logging**: each call as `artifactory: <verb> <path kind> → <status>
    in N ms` (a failure: `failed after N ms: <curl's line>`), the
    listing's counts, `restore of <pkg> <version>: N of M files
    restored`, `credentials saved (encrypted)`. Package names are fine;
    the login never appears.
12. **No fetch from the root.** Root search lists the versions of the
    packages already listed; opening the source fetches, and a listing
    is kept `FRESH` (60 s) across opens.

## Files

- `src/sources/artifactory/mod.rs`, `api.rs`, `names.rs`, `creds.rs`,
  `tests.rs`; fixtures `src/sources/testdata/artifactory-*.json`.
- `src/sources/mod.rs` (`SourceId::Artifactory`, `Action::Artifactory`,
  the registry, its key editor), `src/sources/env.rs`
  (`KeyEditor::secret_fixed`).
- `src/app.rs` (the op, `Ctrl+Enter` on a row and in a detail, the
  footer, `secret_fixed`, the hotkey's event, config sync, hide).
- `src/main.rs` (`Event::ShowArtifactory`, the binding), `src/config.rs`
  (`artifactory_url`, `artifactory_alias`, `artifactory_hotkey`),
  `src/settings.rs` and `src/settings_app.rs` (the Artifactory section,
  Show Artifactory).

## Tests that must pass

- `names`: real-world sdist and wheel names (PyPI's and the alias's
  shapes, build tags, local versions, PEP 625 sdists), PEP 440 reading,
  normalising and ordering, the alias matching any separators and case.
- `api`: times, the curl config's quoting, percent-encoding, the AQL
  query, error messages, the files' words.
- `creds`: encrypted, 0600, another key refused, `Debug` blind.
- `artifactory::tests` against the fake Artifactory on 127.0.0.1 with
  the real curl: the levels and typing, Basic auth on every call but
  ping, the press-twice restore of exactly one version's files and the
  list read again, a partial restore, 404, 409 and 400, the AQL fallback,
  a refused login and a dead port as error rows, Test connection, the
  login typed and saved, argv only `-K -`, the registry order.
- `app::tests`: the login through the key modes, a restore with
  `Ctrl+Enter` twice.
- The four gates: `cargo fmt --check`, `cargo clippy --all-targets -- -D
  warnings`, `cargo test`, `cargo check --target x86_64-pc-windows-gnu`.

## Not verified (no real Artifactory)

- Whether the user's instance answers AQL to their login (Test
  connection says), and `$match`'s case rule.
- Whether `trash.originalPath` holds the file's path or its folder's
  (both are handled), and whether a restore over an existing file
  answers 409 (Pluck checks first and never tries).
- The exact text of a real 403 to AQL; any 4xx falls back.

## 3.17.4: three settings, the repository among them

"the artifactory view needs three entries. the base url, then the
repository and then package prefixes. for example url is
artifactor.xyz.com repository is pypi-prereleases-local, package prefix
is xxx-xxxx." (the user, 2026-11-06)

### Decisions

1. **Three settings, in that order.** Settings › Artifactory: **Base
   URL** (`artifactory_url`), **Repository** (`artifactory_repo`, new),
   **Package prefixes** (the label only; the key stays
   `artifactory_alias`, so a 3.15 config loads unchanged). Each field's
   hint is an example; the note under them gives all three. Repository
   and prefixes are comma-separated lists, trimmed (`api::repos`: each
   repository's `/`s too, no repeats).
2. **The base URL as typed.** `api::normalize_base`: trimmed, no
   trailing `/`, `https://` when it names no scheme (config.json says so
   after). Every call is `<base>/api/...` (`api::url`), and on a JFrog
   Platform host the REST API lives under `/artifactory`, so a bare host
   would 404. Appending `/artifactory` unasked would be wrong on an
   instance served at the root (a reverse proxy), so neither is
   guessed: a base not ending in `/artifactory` is pinged as typed and,
   when that is not Artifactory's answer (`OK`, or a 401/403 from an
   instance that wants a login even for ping; a 404, or a page that is
   not `OK`, is not), as `<base>/artifactory` (`api::resolve`). The one
   that answers is used and kept for that URL (the Refresh row says
   `the API answered at …`); neither: the listing fails with both URLs
   and what each said, and nothing else is asked. A dead host is not
   pinged twice. Test connection prints a `ping` line per URL tried,
   `base URL  … using <base>/artifactory` when it moved, and, when
   neither answered, "check the base URL … e.g. `<host>/artifactory`".
3. **The repository narrows the listing.** With repositories set, only
   `auto-trashcan/<repo>/` is read: the AQL find becomes
   `"$and":[{"$or":[{"path":"<repo>"},{"path":{"$match":"<repo>/*"}},…]},
   {"$or":[names…]}]` (a non-admin's AQL may need the path named, which
   is probably why the work account needs this); the fallback lists each
   `api/storage/auto-trashcan/<repo>?list&deep=1&listFolders=0` (its
   `uri`s relative to that folder) and never the whole trash can. A
   repository's folder that 404s, in a trash can that is there, holds
   nothing; a missing trash can is still the error. Whatever comes back
   from outside those folders is dropped. Restores still go to
   `trash.originalRepository`/`trash.originalPath`. Test connection adds
   a `repository` line for each (its folder in the trash can) and asks
   AQL over the same paths.
4. **No repository: as before**, with a row "Set the repository in
   Settings (recommended)" (Enter opens Settings). A missing URL or
   prefixes still blocks the listing ("Set the base URL and package
   prefixes in Settings").

### Files

- `src/config.rs` (`artifactory_repo`, `normalize_base` applied),
  `src/settings.rs` (the three fields), `src/app.rs` (`set_config`).
- `src/sources/artifactory/api.rs`: `normalize_base`, `repos`,
  `needs_resolving`, `resolve`/`Resolved`, `aql_find`, `aql_query`'s
  repositories, `in_repos`, `file_list`, `parse_storage_list`'s folder,
  `test`'s ping and repository lines.
- `src/sources/artifactory/mod.rs`: `set_config(url, repo, alias)`, the
  base found (`base`), the recommendation row, Help, the module docs.
- Fixtures: `artifactory-aql.json` and `artifactory-storage-list.json`
  gain `xxx-xxxxxxx-scheduler 0.3.0.dev2` (sdist and wheel) deleted from
  `pypi-prereleases-local`.

### Tests

- `config`: the round trip and trimming, a host alone getting
  `https://`, a 3.15 config loading.
- `api`: `normalize_base`, `repos`, `in_repos`, the AQL query with one
  and two repositories (and that its find is JSON), a repository's file
  list, `resolve` (as typed, moved, neither, a dead host, a base already
  ending in `/artifactory`).
- `artifactory::tests` on the fake (now served under `/artifactory/`,
  `/` or elsewhere): a repository through AQL and its restore; two
  repositories and an empty one through the file list; a host alone
  finding `/artifactory` (and not asking again, restoring there, Test
  connection's lines); an API at the root used as typed; neither
  answering.

### Not verified (no real Artifactory)

- How the user's instance answers a bare host's `api/system/ping`
  (assumed a 404 or the Platform UI's page; either moves to
  `/artifactory`).
- Whether AQL's `$match` on `path` reaches deep paths (`<repo>/*` for
  `<repo>/a/b`); the fake assumes it does, and the results are filtered
  by folder either way.
