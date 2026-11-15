# No Chromium

> **Shelved 2026-10-28.** The user chose to keep Chromium for the experience and harden it instead (`security-hardening.md`). Revisit when Servo or WebKit can carry Entra, Teams and Outlook.

## Goal

Remove Chromium (CEF) from Ermine. The long-term aim is a memory-safe, extensible browser
whose code and engine are as much Rust as the web allows. The work must keep the user's daily
sites working: Entra SSO, Teams (calls and screen share), Outlook web, GitHub. It must also keep
the features that make Ermine Ermine: keys, modes, hints, caret, panes, RPC and scripts.

## Design

### Where we are

- About 2.5k of the app's 17.5k lines touch CEF, through 18 handler traits and 26 callbacks.
  `ermine-core` is engine-agnostic already.
- Five Chrome DevTools-protocol methods carry the page-side features:
  - `Runtime.evaluate`, about 15 sites;
  - document-start scripts, 3 sites;
  - `Input.dispatchMouseEvent`, 5 sites (trusted clicks for hints);
  - `Page.captureScreenshot`, 1 site;
  - `Page.enable`.
- Every engine has native equivalents of those five, so **the seam is per capability, not
  per DevTools call**.
- The capabilities that are hard for every alternative:
  - header injection with async continue, including subframes (Entra);
  - dynamic per-request blocking;
  - trusted synthetic clicks;
  - WebRTC with screen share (Teams);
  - Kerberos and proxy;
  - downloads, find and print.

### The engines (late 2026; sources in the research notes, summarised)

| | Chromium-free | Memory-safe engine | Daily sites today | Fit with Ermine |
|---|---|---|---|---|
| **CEF** (today) | no | no (C++) | all | done |
| **WKWebView** (macOS) / **WebKitGTK, WPE** (Linux) | yes | no (C++) | Teams supports Safari; Entra SSO through the OS plug-in once the bundle id is allowlisted | no http interception (blocking only through compiled content rules, headers on main-frame loads only); 0 MB bundle on macOS |
| **Servo 0.7** (Rust + SpiderMonkey) | yes | mostly (JS is C++) | Gmail and Google Photos render; no Microsoft 365 reports; **no WebRTC**, downloads, find, print, proxy or Negotiate | good embedder input API, `load_web_resource` interception, OpenGL rendering (not wgpu), API breaks monthly |
| **Blitz** (Rust, no JS) | yes | yes | none (no JS) | renders into wgpu; fine for `ermine://` pages, Markdown and JSON |
| **Rust JS engines** (Boa 95.6% test262, Nova ~80%) | | yes | none | no JIT, no DOM binding; not an engine on their own |

### Decisions

1. **The engine seam comes first, whatever engine comes next.**
   - Traits `Engine`, `View` and `EngineEvent` in `ermine-app`, at the capability level:
     - `eval(code) -> result` and fire-and-forget eval;
     - `add_document_script`;
     - `click_at(x, y, trusted)`;
     - `screenshot`;
     - a page→shell message channel;
     - `find`, `print`, `zoom`, history and focus;
     - a `NetworkPolicy` (block, add headers, async-continue where supported);
     - downloads, auth challenges, permissions and popups.
   - CEF is the first implementation and nothing user-visible changes.
   - Each backend declares its capabilities (`Caps`), and the shell degrades per capability
     with a clear message, never silently.
   - *Why:* it is useful even if no second engine ever ships. It untangles the shell from CEF,
     makes the shell testable with a fake engine, and every later step depends on it.
2. **Two goals, two engines.**
   - "No Chromium" can come quickly from WebKit.
   - "Memory-safe engine" comes only from Servo, and only over years. Its blockers for these
     sites are WebRTC and Microsoft 365 compatibility.
   - The plan pursues both behind the seam: WebKit to drop Chromium, Servo to replace WebKit
     site by site as it matures.
   - *Why:* waiting for Servo alone keeps Chromium for years. WebKit alone removes Chromium but
     not C++.
3. **Engine choice per site and per window.**
   - `content.engine` with `[[pattern]]` overrides; a tab's panes may mix engines.
   - Ermine's own pages (`ermine://`, Markdown, JSON) move to Blitz early. They are ours, they
     need no JS, and that makes them the first pure-Rust surface.
   - *Why:* it lets a Rust engine take real traffic years before it can take Teams.
4. **Contribute upstream; never fork an engine.**
   - Anything Servo lacks that Ermine needs is built *in Servo* and sent upstream (table
     below).
   - Ermine builds only Ermine-layer pieces.
   - *Why:* the user cannot maintain a browser engine alone. Servo has a funded team, and work
     upstream is shared. The contribute items above total about 6–9 engineer-months, excluding
     WebRTC. Building our own engine from html5ever, Stylo, Taffy, Vello and Boa is Blitz plus
     JS: reaching Microsoft 365 compatibility would take a funded team years (Ladybird is
     still pre-alpha), so: don't.
5. **Memory safety is not the whole of security.**
   - **Gains:** a Rust engine removes the memory-safety bug classes, which are about 70% of
     Chromium's serious bugs.
   - **What Chromium has and a young engine lacks:**
     - a sandboxed renderer process per site (site isolation);
     - weekly security releases;
     - fuzzing at scale;
     - Spectre mitigations.
   - **Servo today:** a multiprocess mode and a sandbox (gaol) exist but are not the default.
   - **What Ermine's security story needs:**
     - process isolation on by default for any backend that takes untrusted sites;
     - a pinned engine version with a fast update path (as the release ritual does for CEF);
     - fuzzing of Ermine's own parsers (config, bookmarks, RPC, markdown);
     - the security pass's findings applied to the Ermine layer, whatever the engine.

### Build, contribute or wait (for Servo)

| Missing piece | Choice | Rough effort | Builds on |
|---|---|---|---|
| Header injection / modify-and-continue in `load_web_resource` | contribute | 1 engineer-month | Servo's net crate (hyper) |
| Downloads delegate | contribute | 1–2 months | net + the embedder API |
| Find in page | contribute | 1–2 months | layout text runs |
| Print / PDF export | wait (or contribute later) | 3+ months | WebRender capture |
| Proxy | contribute | 1 month | hyper / hyper-util |
| Kerberos/Negotiate | contribute | 2 months | macOS GSS.framework / libgssapi (C) |
| Trusted clicks, key routing for hints | build (in Ermine, over `notify_input_event`) | weeks | Servo's embedder input API |
| Client certificates, certificate-error decisions | contribute | 1–2 months, ~1 month | rustls |
| Custom schemes (if not public), cookie visiting/pruning | contribute | ~1 month each | Servo's protocol registry, `site_data_manager` |
| Private windows (isolated storage) | contribute | 2–3 months | Servo's storage threads |
| Per-URL JS/images/storage, mute | contribute | 1–2 months, <1 month | Servo prefs |
| Rendering into our wgpu surface (Servo is OpenGL/surfman) | contribute, or a child view per pane like CEF today | 1–2 months | surfman, wgpu-hal interop |
| WebRTC (calls, screen share) | wait (or contribute: 1–2+ engineer-years) | the integration is the work | webrtc-rs (Sans-I/O rewrite in pre-release), ScreenCaptureKit |
| Media (H.264, MSE) | wait | years in pure Rust | GStreamer (C) today; symphonia covers audio only |
| DRM (Widevine) | wait (licensing, not code) | n/a | — |
| A Rust JS engine for the modern web | wait | putting Boa/Nova into Servo is 3–5+ engineer-years (bindings, GC rooting); JIT parity with V8 is far beyond that | Boa (95.6% test262), Nova (~80%) |
| Process isolation by default | contribute | months | Servo multiprocess + gaol |

### Stages

| Stage | What | Size | Exit criterion |
|---|---|---|---|
| 0 | Spikes (below), no product code | 1–2 weeks | each spike answered yes/no with evidence |
| 1 | Engine seam, CEF behind it, a fake engine for tests | 3–5 weeks, ~2.5k lines touched | the smoke suite passes unchanged; the shell compiles without `cef` in its signatures |
| 2 | Blitz for `ermine://` pages, Markdown and JSON | 2 weeks | Ermine's own pages render without Chromium |
| 3 | WKWebView backend (macOS), opt-in per site | 2–3 months, 2.5–3.5k lines | the checklist passes on WKWebView for the opted-in sites |
| 4 | `content.engine` per site/window, mixed panes | 2–4 weeks | panes of two engines in one tab |
| 5 | WKWebView default on macOS; CEF removed from the macOS bundle | — | the checklist passes for 2–4 weeks of daily use |
| 6 | Linux: WPE or WebKitGTK backend | 2–3 months after a spike | the same on megabox |
| 7 | Servo opt-in per site, then default for sites that pass; WebKit shrinks site by site | ongoing | Servo LTS has the contributed hooks |

### Spikes (stage 0, in this order)

1. **WKWebView and Entra.** Does the Enterprise SSO plug-in engage natively for
   `com.dhishumb.ermine` (allowlisted) with no header code, including silent-auth iframes?
   This must run on the user's managed Mac; the sandboxed harness cannot load
   `login.microsoftonline.com` reliably.
2. **Trusted clicks.** Do NSEvents posted to a WKWebView carry user activation, so that
   `target=_blank` and popups work?
3. **Teams in WKWebView.** Calls, `getDisplayMedia` with the permission delegate (WebKit bugs
   274896/271688), and user-agent acceptance.
4. **Keys.** Interception before WebKit (⌘ chords, IME, the edit chords) against today's
   `on_pre_key_event` semantics.
5. **Blocking.** Content-rule-list limits: EasyList plus host lists, compile time, and the
   rule cap per list (the `adblock` crate can emit content rules).
6. **Servo.** Can a `WindowRenderingContext` live in a child NSView next to wgpu? Can
   `load_web_resource` block and add headers?
7. **Linux.** WPE Platform frames into wgpu, or WebKitGTK inside a winit X11 window.

## Files

- **Stage 1:**
  - new `crates/ermine-app/src/engine/{mod.rs,cef.rs,fake.rs}`;
  - `shell.rs` (the CEF handlers at ~4080–4830 and the platform glue at ~4830–5159 move to
    `engine/cef.rs`);
  - `shell/panes.rs`, `shell/windows.rs`, `shell/hints.rs`, `shell/scripts.rs`,
    `shell/marks.rs`, `shell/caret.rs`, `shell/extra.rs`, `shell/spawn.rs`,
    `shell/downloads.rs`, `shell/rpc.rs`;
  - `scheme.rs`, `cookies.rs`, `fetch.rs`, `main.rs`, `mac.rs`, `keymap.rs`;
  - `docs/dev/ARCHITECTURE.md`.
- **Stage 2:** `engine/blitz.rs`, `shell/pages.rs`; the workspace adds `blitz-*` behind a
  feature.
- **Stage 3:** `engine/webkit_mac.rs` (objc2-web-kit), `xtask` (bundle without CEF behind
  a feature), `blocking.rs` (content-rule compilation).
- **Stage 4:** `ermine-core` `settings` (`content.engine`), `config`, `panes`.

## Tests that must pass

- Stage 1:
  - `cargo test -p ermine-core` unchanged;
  - new shell tests against `engine::fake` (key routing, pane focus, hint flow, prompts,
    RPC dispatch) that need no CEF;
  - `tests/smoke.sh` passes unchanged on megabox (Vulkan and GL);
  - the macOS key-harness checks in `docs/dev/TESTING.md` pass;
  - `tools/check-interfaces.py` exits 0. No interface changes are allowed in stage 1.
- Stage 2: `ermine://help/*`, `ermine://bookmarks`, `ermine://tabs` and the `do?token`
  actions behave the same under Blitz (smoke checks), and Markdown/JSON files render.
- Stage 3+: the checklist below, per engine, recorded in `docs/ENGINES.md`.

### The checklist (before an engine is the default for a site class)

- [ ] **Entra:** sign-in is a compliant device; `ermine://sso` shows the attempt; silent-auth
  iframes refresh tokens (Teams, Outlook).
- [ ] **Teams:** chat; 1:1 and group calls with mic and camera; outgoing screen share; incoming
  share.
- [ ] **Outlook web:** mail, calendar, attachment download and upload, notifications, compose,
  and `edit-text` in compose.
- [ ] **GitHub:** sign-in with passkey/WebAuthn, code view, PR review, file upload.
- [ ] **Hints:** `target=_blank` with user activation, shadow DOM, same-origin frames, menus
  and dialogs.
- [ ] **Page features:** caret mode, insert-mode auto enter and leave, `fake-key`.
- [ ] **Scripts, styles and blocking:** greasemonkey at document-start, user stylesheets,
  adblock.
- [ ] **The rest:**
  - downloads with the prompt;
  - find, print, zoom;
  - private windows;
  - proxy and Kerberos;
  - client certificates;
  - cookie pruning;
  - session restore;
  - crash recovery;
  - RPC `eval`.

## Measurement

- **Coupling:** lines and files that name `cef::` outside `engine/cef.rs`. The target is 0 after
  stage 1; record the before and after counts.
- **Bundle size and RSS:** compare CEF and WKWebView on the same 10-tab session, measured
  after the memory pass establishes the method.
  - **Noise to control:** the same sites, logged in, idle 5 minutes before measuring; no
    other builds running; every helper process included.
- **Startup to first frame and to first tab** (already logged: `first chrome frame`, `pane
  opened elapsed=`), with 5 runs per engine and the median taken.
- **Checklist pass rate per engine,** dated, in `docs/ENGINES.md`.
- **Servo tracking:** each LTS, re-run the checklist and the hooks table above.

## Builder brief

> **Stage 0 + 1 only.**
>
> Read `CLAUDE.md`, `docs/dev/ARCHITECTURE.md` and this plan. Base the branch on the latest
> `origin/main`.
>
> **The disk is tight:**
> - build with `CARGO_INCREMENTAL=0`;
> - point `CEF_PATH` at an APFS clone (`cp -c`) of an already extracted CEF;
> - no release builds;
> - delete your worktree's `target/` when done.
>
> **Stage 0:** run spikes 2, 4 and 5 on macOS, in a scratch crate outside the workspace using
> objc2-web-kit, and report the evidence. Spike 1 (Entra) and spike 3 (Teams) need the user's
> managed Mac: write a minimal WKWebView test app and the steps for the user to run them.
>
> **Stage 1:** introduce `engine::{Engine, View, EngineEvent, Caps}` at the capability level
> described in Decision 1, and move every CEF use behind `engine/cef.rs`.
> - Add `engine/fake.rs` and shell tests on it.
> - Keep behaviour identical: same keys, same timings, and the same thread-local and pump
>   rules (CLAUDE.md "Hard-won rules").
> - No interface or setting changes.
>
> **Gates:**
> - fmt;
> - clippy for the crates you touched, with no new warnings in `ermine-app`;
> - `cargo test -p ermine-core -p ermine-app`;
> - `cargo xtask bundle` and the key-harness checks;
> - `tools/check-interfaces.py`.
>
> Do not bump the version or edit CHANGELOG.
>
> **Report:**
> - the coupling count before and after;
> - the trait surface;
> - the spike results;
> - anything that would not fit the seam.
