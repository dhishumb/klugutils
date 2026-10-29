# Checkpoint

Plan: `docs/plans/road-to-1.0.md` (done). Now: 1.1.0, driven by the user's feedback.

## State (2026-10-29)

- **1.1.2 published and installed** (v1.1.2 = 7f05215, the memory pass: bounded undo
  stack, DevTools calls of closed panes fail, two swapchain images, `ermine://version`
  counters, `tools/memstat.sh`; megabox 66/66 on Vulkan and GL). 1.1.1 = 094568b,
  1.1.0 = 3aa7871. macOS asset only; installed in /Applications (unsigned).
  - Memory numbers (release, footprint): idle 226 MB, 10 real sites 1238 MB vs Chrome
    1325 MB. No per-cycle growth in Ermine state. Not done, proposals only: tab discarding
    (~70% saving on 10 tabs; needs pane-id indirection over RPC), `--process-per-site`
    (582 -> 312 MB on 10 same-site tabs) as an opt-in via `qt.chromium.process_model`.
- **Linux uploads** (1.1.0, 1.1.1, 1.1.2 tarballs built on megabox) are blocked by the
  permission check; the user decides whether to drop them from the ritual or run the
  upload themselves.
- **Security pass in progress:** two builders, items 1+2+4 (cef-check, sandbox evidence,
  device-API denials) and item 5 (Ermine-layer audit, docs/SECURITY.md). Then the CEF
  upgrade as its own release, then items 3 (JIT) and 6 (fuzzing).
- **Known gaps from 1.1.0:**
  - spellcheck: CEF `set_preference` returns 0 for every pref; Alloy shows no underlines;
  - notifications: permission wired, macOS banner display not verified;
  - `auto_save.session` defaults to false, so there is no crash restore unless the user sets it;
  - `shell.rs:5108` has an unused assignment `seen` (Linux warning);
  - 24 clippy lints in ermine-app predate this work (clippy 1.98).
- **No CI gate. Keep it lean. Disk rules** (memory: feedback-disk-hygiene).

## After 1.1.0 (the user's order, 2026-10-28)

1. ~~Memory usage pass~~ (done in 1.1.2).
2. Security pass: `docs/plans/security-hardening.md`, in this order:
   - the CEF update routine (`xtask cef-check`) and the move to the newest CEF;
   - verifying the sandbox and site isolation;
   - device-API denials;
   - the Ermine-layer audit;
   - the per-site JIT setting;
   - fuzzing.
3. `docs/plans/no-chromium.md` is written and **shelved**: the user keeps Chromium for the
   experience, hardens it, and customises Ermine.

Also queued: the built-in JSON and Markdown viewers, in Rust (`ermine_core::markdown`
exists), and the docs builder's findings: about 257 settings never read; `[[`/`]]`,
`tab-focus stack-*` and `prompt-fileselect-external` bound but not implemented; per-site JS
and image toggles applied only at browser creation; PKGBUILD may miss libxkbcommon-x11,
libxcursor and libxi.

## Ideas parked (the user wants to think on them)

- A local scam/fraud-style risk engine. It would score navigations and page behaviour
  against the user's own baseline (history and bookmarks):
  - look-alike domains;
  - a password field on a new domain;
  - a Microsoft sign-in page on a host that is not an Entra authority;
  - clipboard writes without a gesture;
  - installers from brand-new domains;
  - threat lists (URLhaus, OpenPhish) through the adblock engine.

  Actions would scale with the score (hint, ask, block), each alert would say why, and alerts
  would show on `ermine://security` and go out as RPC events. It fills a real gap: CEF has no
  Safe Browsing. Proposed as security-plan item 7; the user said "lets revisit that".
