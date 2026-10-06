# Daily-driver gaps — backlog (2026-10-05 sweep)

kludge is meant to replace LazyVim/Zed, Bruno, lazygit, a set of custom
utilities and OneNote. Four read-only sweeps compared each tab against
its comparator; this is the ranked result. Each tier-1 group has its
own plan; the rest is the backlog.

## Tier 1 — plans

- Editor: `docs/plans/editor-daily-driver.md`
- Git: `docs/plans/git-parity.md`
- HTTP: `docs/plans/http-scripting.md`

## Tier 2 — backlog

Notes (vs OneNote)
- Rendered markdown view (tables, code blocks with highlighting) beside raw.
- Full-text search over bodies regardless of the embedder.
- Sync to a folder of `.md` files on disk (git-able), two-way.
- Trash / undo delete; `f` follows the link under the cursor, not the first.
- Checklist toggle from the rendered view; templates; daily note; sort options.

Files (vs yazi)
- Marks apply to `dd` too; trash instead of permanent delete.
- In-directory filter; sort options; bookmarks / recent dirs; bulk rename.
- Directory sizes; symlink marker + target; fuzzy jump without external `fzf`.

HTTP (vs Bruno), second pass
- Cookie edit / clear; client certs; Digest / SigV4 / NTLM auth.
- History search; diff two live responses; folder / collection scripts.
- Runner iterations, data files, report export; Insomnia / HAR import;
  Postman / OpenAPI export; codegen beyond curl.

Git (vs lazygit), second pass
- Cherry-pick, revert, reset-to-commit, tags, reflog undo.
- PR checkout, PR "request changes", inline PR comments.
- Worktrees, submodules, custom commands, bisect.

## Tier 3 — backlog

- Chat utilities: `!ts` `!uuid` `!b64` `!jwt` `!url` `!json` `!calc`,
  scratchpad, snippets, clipboard history, `!http`.
- "Send selection to chat" from any tab.
- Cloud: CloudWatch logs, SQS, Lambda, SSM / Secrets Manager; DynamoDB
  query; Valkey writes.
- App: colour scheme config, in-app session list / switch, update check,
  `.editorconfig`.

## Doc / code mismatches to fix with the HTTP pass

- `crates/kludge-tab-http/CLAUDE.md` lists an OAuth2 `refresh_token`
  grant that `OAuthGrant` does not have.
- `HTTP_RESPONSE_HERE` advertises a "Timeline" sub-tab that does not
  exist in `RESPONSE_TABS`.
