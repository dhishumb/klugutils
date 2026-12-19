# Pluck — notes for coding agents

Read `docs/DEVELOPER.md` for the shape and `docs/USER_GUIDE.md` for
what the user sees.

## Tests

- Every bug the user reports gets an end-to-end scenario that fails
  before the fix, in the same change: Tier A drives the real panel
  headless (`src/scenarios/`), Tier B the CLI (`tests/scenarios/`).
  `docs/TESTING.md` says how; break the fix once and quote the failure.
- A scenario never opens a window, runs `open`/`osascript`, reads the
  Keychain or reaches the network: stand-ins on the scratch `PATH`, and
  `calls/FORBIDDEN` fails it.
