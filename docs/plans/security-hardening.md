# Security hardening

## Goal

Keep Chromium, for the experience, and make Ermine as hard to exploit as a Chromium-based
browser can be. That means staying current on Chromium's security fixes, making sure its
sandbox and site isolation are really on, cutting the attack surface we don't use, and
auditing Ermine's own (Rust) layer. Decided 2026-10-28; `no-chromium.md` is shelved until
Servo or WebKit can carry the user's daily sites.

## Design

1. **CEF update routine. This is the biggest lever.**
   - Chromium ships security fixes about weekly; Ermine is pinned to CEF 156 (`cef` crate,
     CEF 156.0.14 per CLAUDE.md).
   - Add `cargo xtask cef-check`:
     - read the newest stable CEF build for each of Ermine's platforms from the CEF build
       index (`cef-builds.spotifycdn.com/index.json`) and the newest `cef` crate release;
     - print current vs latest, and whether the Chromium version behind it has a newer
       security release.
     - It only reads; it never changes `Cargo.toml`.
   - `docs/RELEASING.md` gains a step: run `cef-check` before every release. A newer CEF is
     its own patch release ("CEF 15x.y.z: Chromium security fixes"), smoke-tested on megabox
     like any other.
   - `ermine://version` already shows the Chromium version. Add "CEF build date" and a line
     when it is more than 30 days old.
   - *Why:* a stale Chromium is the main real-world risk, and every other measure is worth
     less than staying patched.
   - **First action:** move to the newest CEF the `cef` crate supports, as its own release
     after 1.1.0.
2. **Sandbox and site isolation, verified rather than assumed.**
   - macOS: CEF's sandbox depends on how the helpers are built (`cef_sandbox` linking, helper
     entitlements, `no_sandbox` in `Settings`). Linux: `chrome-sandbox` is left non-setuid, so
     the user-namespace sandbox must engage.
   - Site isolation: `--site-per-process` is the desktop default; confirm that Alloy keeps it.
   - Ermine logs one startup line, `sandbox: on|off (reason)`, `site isolation: on|off`, and
     shows it on `ermine://version`.
   - If the sandbox is off on any platform, fix that before anything else in this plan.
   - *Why:* the sandbox is what turns a renderer bug into a contained crash rather than a
     compromise.
3. **The JavaScript JIT, per site where possible.**
   - Add the Ermine-only setting `content.javascript.jit` (Bool, default `true` so the
     experience stays as it is).
     - If CEF 156 exposes Chromium's JavaScript-optimizer content setting through
       `RequestContext::set_content_setting`, the setting supports `[[pattern]]`, so a user
       can turn the JIT off by default and on for Teams, Outlook and GitHub.
     - If not, it is global and needs a restart (`--js-flags=--jitless`), and private windows
       may run without the JIT.
   - Document both recipes in CONFIG.md.
   - Turning the JIT off also allows dropping the macOS `allow-jit` entitlement, if CEF does
     not need it otherwise; investigate.
   - *Why:* JIT bugs are the most exploited class in every browser, and Edge's
     enhanced-security mode is the precedent.
4. **Attack-surface defaults.**
   - The permission handler (1.1.0's parity work) denies by default, without a prompt, the
     device APIs Ermine has no UI for: WebUSB, WebHID, Web Serial, Web Bluetooth, MIDI with
     sysex.
   - Verify:
     - no remote-debugging port is ever opened;
     - `ermine://`/`qute://` pages cannot be framed by web pages;
     - web pages cannot navigate to `ermine://` action URLs (the `do?token` check covers
       actions; check the plain pages too);
     - `file://` pages cannot read other files.
   - Each default gets a setting only if a user would plausibly want it on.
   - *Why:* features nobody uses are pure risk.
5. **Ermine's own layer.** Rust, but logic bugs are still bugs. Audit each item and fix what
   is found:
   - **RPC socket:** directory 0700, socket 0600, peer uid check (`getpeereid`/`SO_PEERCRED`),
     no TCP ever.
   - **`ermine://` pages:** HTML escaping everywhere; tokens are per run and unguessable
     (`getrandom`), compared in constant time, refused from non-`ermine://` frames; scheme
     handler paths cannot traverse.
   - **Markdown renderer (`ermine_core::markdown`):** raw HTML is escaped (it is, by design),
     **and link targets are restricted** to http(s), mailto, relative and `ermine://`, with
     no `javascript:` or `data:`. Help pages are privileged `ermine://` origins. The planned
     `.md`/JSON viewers must render in the document's own origin, never in `ermine://`.
   - **Downloads:** a suggested filename cannot escape the chosen directory (`..`, absolute
     paths, NUL); `downloads.location.directory` is created 0700.
   - **Userscripts and editor:** the FIFO and temp files are 0600 in a 0700 directory; the
     `QUTE_*` env does not leak secrets; `spawn` never goes through a shell unless asked
     (`:spawn -s`).
   - **Greasemonkey:** `@require` over plain http is refused; scripts match only their
     `@include`/`@match`.
   - **Block-list fetch:** https only.
   - **Entra:** the header injection only for the configured authorities, never to other
     hosts after a redirect.
   - **Config, sessions and bookmarks parsing:** no panics on hostile input (fuzzed, below).
6. **Fuzzing the pure core.**
   - `fuzz/` (cargo-fuzz, outside the shipped binaries) with targets for:
     - the key parser and keystring syntax;
     - the command-line splitter and parser;
     - the config TOML loader and `[[pattern]]` matching (`urlmatch`);
     - bookmarks.toml and the importers;
     - the markdown renderer;
     - the RPC request parser.
   - Run each for 10 minutes before this pass ships; corpus under `fuzz/corpus` (small).
   - *Why:* it is cheap, it keeps the Rust layer as sound as the language promises, and it
     costs nothing in the shipped browser.
7. **Lean.** No new runtime dependencies beyond what a fix needs (`getrandom` is likely in the
   tree already). cargo-fuzz is a dev tool. Each item ships as it is done, as patch or minor
   releases, not one big bang.

## Files

- `crates/xtask/src/` (new `cef_check.rs`), `docs/RELEASING.md`.
- `crates/ermine-app/src/main.rs`, `bin/ermine_helper.rs`, `crates/xtask` bundling (sandbox,
  entitlements), `shell/pages.rs` (`ermine://version`).
- `crates/ermine-core/src/settings.rs` and `tools/gen-settings.py` (`content.javascript.jit`),
  `config.rs`.
- `crates/ermine-app/src/shell/permissions.rs` (1.1.0) for the device-API denials.
- `crates/ermine-app/src/rpc.rs`, `scheme.rs`, `shell/pages.rs`, `shell/downloads.rs`,
  `shell/spawn.rs`, `src/process.rs`, `greasemonkey.rs`, `fetch.rs`, `entra.rs`.
- `crates/ermine-core/src/markdown.rs` (link sanitising).
- New `fuzz/` (not a workspace member, or excluded from default builds).
- `docs/SECURITY.md` (new, user-facing): what Ermine does, how to report issues, the update
  policy.
- `docs/dev/` security notes.

## Tests that must pass

- **`cargo xtask cef-check`** prints current and latest CEF for macOS arm64 and Linux x86_64
  (network). Unit tests parse a fixture of the index JSON.
- **Sandbox:** the startup line reads `sandbox: on`, `site isolation: on` on macOS (live) and
  on megabox (smoke check reads it from the log).
- **JIT:** with `content.javascript.jit = false` (and per pattern, if supported), a page
  reporting `%IsTurbofanEnabled`-style evidence is not usable. Instead, measure: a JIT-heavy
  micro-benchmark page in `tools/testpages` is at least 3x slower with the JIT off. Default
  behaviour is unchanged.
- **Device APIs:** `navigator.usb.requestDevice`, `navigator.hid.requestDevice` and
  `navigator.serial.requestPort` reject without a prompt (testpage plus smoke check).
- **Core tests:**
  - markdown: `[x](javascript:alert(1))` and `data:` links render as text;
  - downloads: a hostile filename resolves inside the directory;
  - RPC: a socket from another uid is refused (unit-test the check function);
  - the `ermine://` token check is constant time and per run.
- **Fuzz:** every target runs 10 minutes with no crash (reported, not a CI gate).
- **Regression gates:**
  - all existing tests;
  - `tests/smoke.sh` on megabox (Vulkan and GL);
  - `tools/check-interfaces.py` (the new setting gets an INTERFACES row).

## Measurement

- **Patch lag:** days between a CEF stable/security release and an Ermine release with it.
  Target: 7 days or fewer.
- **Audit coverage:** each item in Design 5 is marked checked/fixed/not-applicable in
  `docs/SECURITY.md` with the commit.
- **JIT cost:** the micro-benchmark plus page-load time on 3 real sites (GitHub, a docs site,
  a news site). Median of 5 runs, JIT on vs off, with no other builds running and the same
  network.
- **Noise to control:** a fresh `ERMINE_DIR` per run, cache warmed by one discarded load,
  and the machine otherwise idle.

## Builder brief

> **Security hardening, items 1, 2 and 4 first. Then 5, then 3 and 6.** Each group commits
> separately.
>
> Read `CLAUDE.md`, `docs/dev/ARCHITECTURE.md` and this plan. Base the branch on the latest
> `origin/main` (1.1.0 or later).
>
> **The disk is tight:**
> - `CARGO_INCREMENTAL=0`;
> - point `CEF_PATH` at an APFS clone (`cp -c`) of an extracted CEF;
> - no release builds;
> - delete your `target/` when done.
>
> **Item 1:** build `cargo xtask cef-check` and the RELEASING step. Report what the newest
> CEF and `cef` crate versions are, and what upgrading would take (API breaks in the `cef`
> crate). Do not do the upgrade in this branch.
>
> **Item 2:** determine, with evidence (process flags via `ps -o args`, CEF settings, helper
> entitlements, Linux namespace check), whether the sandbox and site isolation are on for
> macOS and Linux. Add the startup line and the `ermine://version` rows. If the sandbox is
> off, fix it, or report exactly what is needed.
>
> **Item 4:** add the device-API denials in the permission handler. Verify the `ermine://`
> framing and navigation rules and the remote-debugging-port absence.
>
> **Item 5:** audit each bullet. Fix the problems with tests and list every finding with
> its severity.
>
> **Item 3:** research CEF 156's content-settings types for the JavaScript optimizer. Then
> implement `content.javascript.jit` per site or global, as described.
>
> **Item 6:** set up `fuzz/` with the targets and run each for 10 minutes.
>
> **Live tests:** throwaway `ERMINE_DIR`; drive with `ermine-cli` and `cargo xtask keys`
> only; end with `:quit`; never pkill.
>
> **Gates:**
> - fmt;
> - clippy for the crates you touched, with no new `ermine-app` warnings;
> - `cargo test -p ermine-core -p ermine-app`;
> - `cargo xtask bundle`;
> - `tools/check-interfaces.py`;
> - smoke checks written for megabox.
>
> Do not bump the version or edit CHANGELOG.
>
> **Report:**
> - findings, each with its severity and fix;
> - the CEF upgrade path;
> - the sandbox evidence;
> - JIT feasibility;
> - fuzz results;
> - proposed CHANGELOG entries.
