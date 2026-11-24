# Passwords drill-down and a confirmed master password (Pluck 3.36.0, Yoink 2.0.1)

## Goal

The user, after Yoink 2.0.0 and Pluck 3.35.0 went in on the home Mac (2026-11-23):
"master password should be asked twice and confirmed. also when showing
passwords. show the names. then let the user drill down and get to it with
a reveal option".

1. Yoink asks the 1.x master password twice when it migrates a vault, so a
   typo is caught by the prompt and not only by decryption.
2. Pluck's Passwords lists entries by name; Enter opens an entry, which
   lists its fields with secrets hidden, each copyable, and the secret ones
   revealable in place.

## Design

### Yoink 2.0.1

1. **The migration asks twice on a terminal.** Both places that ask for the
   1.x password confirm it: `yoink migrate` (`cli.rs` `migrate()`) and the
   migrate-first step of `store unlock` (`ops.rs` `unlock`, the
   `State::Legacy` branch). The first prompt stays "Master password
   (Yoink 1.x): ", and the second is "Confirm the master password: ".
   - If the two differ, stop with exit 2 and "the two passwords differ;
     nothing was changed", before anything is decrypted or written.
   - With `--password-stdin` or no terminal, read one line, as now.
     Scripts and tests feed it once.
   - Reason: the user asked for it. Decryption already rejects a wrong
     password, so this only makes the check visible, and costs one more
     prompt per machine, once.
   - The TUI's 1.x unlock path, if it migrates, confirms too. `init` and
     `password change` already confirm. `adopt` and the per-run transfer
     password open an existing file, so they stay at one prompt.
2. **`ls --json` / `get --json` gain `fields`.** This is the list of
   non-empty fields an entry has, with names only and never values: any of
   `password, username, url, notes, card.holder, card.number, card.expiry,
   card.cvv`. Pluck shows only the rows an entry has. Additive: older
   readers ignore it.
3. Version 2.0.1, plus CHANGELOG, the CLI contract comment in `cli.rs`,
   `docs/security.md` (if it mentions the prompt count), and the install.sh
   text ("asks your master password twice").

### Pluck 3.36.0

4. **The list is unchanged:** title, username as the hint, host or kind as
   the tag. **Enter on a login now opens it** (a level whose breadcrumb is
   the entry's title) instead of copying. The same goes for a root-search
   hit. Ctrl+u (copy username) and Ctrl+o (open site, then copy the
   password) still work on list rows. The list footer is "Enter open ·
   Ctrl+u copy username · Ctrl+o open site".
5. **The entry level**, rows in this order, only for fields the entry has
   (from `fields`; if `fields` is absent, an older Yoink, show every row for
   the kind):
   - login: Password `••••••••`, Username `<value>`, Site `<host>`,
     Notes `••••••••`;
   - card: Number `••••`, Holder `••••`, Expiry `••••`, CVV `•••`, Notes;
   - note: Note `••••••••`;
   - a last dim row: the tags and when it was updated.

   Username and Site show their values, which are already in `ls`. Every
   other field is hidden until revealed.
6. **Enter on a field copies it.**
   - Hidden fields go through today's secret path (`reveal` on a thread,
     `paste::paste_secret`: never in history, cleared after `SECRET_LINGER`).
   - Username copies as a normal clip, as Ctrl+u does.
   - Site opens the site and copies the password, as Ctrl+o does.
   - The Password row is first and selected, so Enter, Enter copies a
     password: one key more than 3.35.0.
7. **Ctrl+r on a hidden field reveals it in place.**
   - The value comes from `yoink reveal <id> --field f` on a worker thread
     (stdout pipe, never argv or a log). It is kept in a `Zeroizing<String>`
     in the source only, and shown in that row's text. The footer says
     "Enter copy · Ctrl+r reveal" (or "Ctrl+r hide").
   - It is hidden again on Ctrl+r, on leaving the entry, on the panel
     hiding, and after `paste::SECRET_LINGER` (30 s). The value is then
     zeroized.
   - It is never written to the history, the log, the row cache on disk (if
     any), or search.
   - Ctrl+r is "reload" in tree sources (`app.rs` near 6214). Passwords is
     not a tree source. If it turns out to be one, or Ctrl+r is taken in this
     context, pick a free Ctrl chord, keep the footer truthful, and report
     it.
   - Exit 3 (locked) from `reveal`: the entry shows the locked row, whose
     Enter unlocks in a terminal as today.
8. **Docs:** passwords.rs module doc, Pluck's README/docs key lists,
   CHANGELOG, version 3.36.0, and the `yoink-2.0-spec.sh` fake gains `fields`.

## Files

- Yoink: `products/yoink/crates/yoink-desktop/src/{cli,ops,tui}.rs`, the
  `ls`/`get` JSON writer, `tests/cli.rs`,
  `scripts/{install,migrate-test,klug-update-test}.sh`, `Cargo.toml`s,
  `Cargo.lock`, `CHANGELOG.md`, docs.
- Pluck: `products/pluck/src/sources/passwords.rs`, `src/app.rs` (keys,
  footer, hide on panel hide), `src/sources/testdata/yoink-2.0-spec.sh`,
  `Cargo.toml`, `Cargo.lock`, `CHANGELOG.md`, docs.

## Tests that must pass

**Yoink:**
- At a terminal (expect), `yoink migrate` asks twice. Different answers:
  exit 2, `vault.yoink` byte-identical, no `vault.db`/`vault.key`/
  `*.migrating`. The same answer twice: migrates.
- The same through `store unlock` on a 1.x vault.
- `--password-stdin` with one line still migrates (tests/cli.rs as it is).
- `scripts/migrate-test.sh` reports two prompts answered.
  `scripts/klug-update-test.sh` answers twice and passes 30/30.
- `ls --json` has `fields` with no values, and a test asserts no secret
  value appears anywhere in `ls`/`get` JSON.
- `cargo test`, clippy `-D warnings`, fmt, and `scripts/audit.sh` are clean.

**Pluck:**
- Enter on a list row and on a root-search hit descends into the entry.
- Rows per kind follow `fields`. Without `fields`, every row for the kind
  is shown.
- Enter on Password gives the secret paste op, on Username the username
  op, on Site the site op.
- Ctrl+r with a fake runner shows the value. It is hidden after Ctrl+r, on
  leaving, on panel hide, and after the linger, with the clock injected or
  shortened in tests.
- A revealed value is never in the log or history (the existing log/
  history assertions extended).
- Locked during reveal gives the locked row.
- The footer keys are right for list rows, field rows and revealed rows.
- `cargo test`, clippy `-D warnings`, and fmt are clean.

## Measurement

These are behaviour changes, so the tests above are the measure. No real
Keychain, no real vault, and no user daemons are touched: Yoink tests use
`YOINK_TEST_KEY`/`YOINK_TEST_KEYSTORE` and scratch HOMEs. Pluck tests use the
fake runner. No Pluck daemon is started outside an isolated
`PLUCK_HOME`/HOME, and `ps` at the end shows only the user's own daemon PIDs.

## Builder brief

See each section above. Work only in your worktree, and leave the changes
uncommitted. Never touch the real Keychain items (`dev.dhishumb.yoink` /
`db-key`, Pluck's), the real `~/.klugutils/data`, or the user's running
daemons. Never run a bare `ply`.
