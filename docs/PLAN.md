# klugutils: one repo, one installer, one certificate

> **2026-12-04:** moving old folders ended with the klugutils tag
> `last-migrate`; `klug migrate` (below) now refuses and points at that tag.
>
> **Direction changed 2026-11-20:** see docs/plans/klug-migrate.md. klugutils
> becomes the only home now: development moves in first, then one certificate,
> each product's folder under `~/.klugutils/data/<t>`, and `klug migrate`
> (once per machine), `klug update` and `klug install`. That plan replaces "The
> rule" below (nothing visible changes) and phases 3–6. Phases 0–2 stand as
> history.

## Goal

The user's words (2026-11-14):

> so given how tighly coupled ermine, kludge, issei, pluck, tatami and ply have become i had a thought. maybe lets create a monorepo and have all of them live together. let these prohjects stay how they are but a new folder in which we combine all of them. we can then have scripts for intelligent install and distrubution. the whole cloning of 6 repos building and installing and even entering their own id, securoty management is becoming a royal pain.

On a follow-up: "i think it will be better for the long run".

Asked how, they chose:
- **Source:** "i think 1 since we will have all of them together tested here before going to work. we would need ot plan where we deprecate or remove all of them and migrate them all to this one klugutils". So klugutils mirrors first, gets tested here, then becomes the only home.
- **Install:** "user would clone build but choose what to install really. there could be an instance where we only have some updates to 3 out of 6 so our install needs to be intelligent. we could use sqllite to maintain what is install. sort of like tenants. also can you pull in yoink".
- **Signing:** one shared certificate.
- **Linux:** "can you confirm if all these project will run on linux. other than tatami since i think my goal is to have my own window manager on the box eventually to replace dwm". A Linux check is running; its findings go in "Linux" below.

## Where things are today (2026-11-14)

| Tenant | Repo (private, dhishumb/) | Local clone | Installed (home Mac) | Certificate today |
|---|---|---|---|---|
| ply | plyterm | ~/source/rust/plyterm | 3.5.1 (`ply`, `plyd`, Plyterm.app) | ply-codesign |
| kludge | kludge | ~/source/rust/kludge | 8.3.1 | kludge-codesign |
| issei | issei | ~/source/rust/projectrunner | 3.1.0 | issei-codesign |
| pluck | pluck | ~/source/rust/clippro/pluck | 3.30.0 (Pluck.app, hoarder) | pluck-codesign, hoarder-codesign |
| tatami | tatami | ~/source/rust/aerospace | 1.3.6 | tatami-codesign |
| ermine | ermine | ~/source/rust/qute (current code on origin/main; the checkout itself is an old branch) | 3.2.0 (Ermine.app) | ermine-codesign |
| yoink | yoink | ~/source/rust/pwdmanager/yoink | 0.1.0 (`cargo install`); v1.0.0 released 2026-11-14 at cce4af4 + bump (fd92bcc), desktop only | none |

What this table shows:
- Each tenant has its own `scripts/install.sh`, and Yoink has none. The installers already do the hard part: backup, prove the Keychain key, swap, check, and roll back on failure.
- Pluck's `scripts/upgrade-all.sh` already runs them in order. klug replaces it.
- The tenants can't share one Cargo workspace: egui is 0.36 in Pluck and 0.37 in Ermine, and other dependencies differ too. Each stays its own workspace.

## Design

### 1. Layout
```text
klugutils/
  klug                 a shell shim: builds tools/klug on first use (or when stale), then runs it
  klug.toml            the manifest: tenants, upstreams, pinned tags, binaries, requirements
  products/<tenant>/   each tenant's full source and history (git subtree), one per tenant
  tools/klug/          the klug CLI (Rust, its own workspace, rusqlite)
  shared/              later: what tenants duplicate today (codesign-lib.sh lives in 4 repos)
  docs/PLAN.md         this file
```
**Why subtree and not submodules:** one clone gets everything, nothing has to be initialised, and the full history comes along. That history is what lets development move here later without losing `git log` or `blame`.

### 2. The registry: tenants in SQLite
`~/.klugutils/registry.db`, created with mode 600 and the schema version in `user_version`. It is plain SQLite, not SQLCipher: it holds versions, hashes, paths and results, never a secret, key or token.

```sql
tenants(name PRIMARY KEY, selected, state,            -- state: ok | failed | outside | never
        installed_version, installed_tree, installed_commit,
        binaries_json, binaries_sha256_json, identity, installed_at)
runs(id PRIMARY KEY, started, finished, host, command, result)
steps(run_id, tenant, from_version, to_version, from_tree, to_tree,
      result, backup_path, log_path, seconds)
machine(key PRIMARY KEY, value)                        -- os, arch, identity fingerprint, ...
```
- **Selection:** each Mac selects its own tenants (`klug select pluck kludge issei`). The work Mac might skip Yoink, and a Linux box skips Tatami.
- **Outside installs:** while mirroring, each tenant's own Claude session still installs from its own repo. klug notices this by comparing `--version` and the binary's hash with the registry, and marks the tenant `outside`. `klug adopt` records what's installed when it matches the manifest pin, so klug never reinstalls the same version.
- **Upgrades never disrupt:** the registry is copied before any schema change.

### 3. Intelligent install
- **What changed:** for each tenant, `git rev-parse HEAD:products/<t>` (the subtree's tree hash) is compared with `installed_tree`. Only tenants whose tree changed are built. If 3 of 6 changed, 3 are built.
- **What's required:** `requires` in klug.toml, for example `pluck` requires `kludge >= 8.3.1` and `issei >= 3.1.0`.
  - If a requirement isn't met and that tenant is selected, it joins the plan.
  - If it isn't selected, klug warns and goes on, since every tenant already degrades when another is missing.
- **Order:** a topological sort of `requires`, with ties broken as ply, kludge, issei, tatami, ermine, yoink, pluck. Pluck goes last because it talks to all the others.
- **`klug plan`** prints what would happen and why, and touches nothing. **`klug install [tenants]`** then:
  - runs `products/<t>/scripts/install.sh` (`--upgrade` when the tenant is installed) with `KLUG=1` and, from phase 3, `SIGN_IDENTITY=klugutils-codesign`. It unsets `CARGO_TARGET_DIR`, because every installer reads `target/release` from its own checkout;
  - writes the log to `~/.klugutils/logs/<run>/<t>.log`;
  - checks `--version` afterwards and records the result.
- **The first failure stops the run.** The tenant's installer has already rolled itself back, and the registry says `failed`. Running `klug install` again carries on from there.
- **No leftovers:** a tenant's `build_dirs` (`target`, plus `dist` or `bundle` where it has them, all git-ignored) are removed after it installs, whether it succeeded or failed (`KEEP_BUILD=1` keeps them).
- **Other commands:** `klug status` lists each tenant (selected, installed, pinned, changed, state). `klug history` shows the runs.

### 4. One certificate
`klug identity create` makes a self-signed code-signing certificate, `klugutils-codesign`, in the login keychain. Trusting it takes your password once per Mac. The private key never leaves that Mac and is never in the repo.

**Moving a tenant over:**
- One tenant at a time, with an ordinary `klug install` that signs with the new certificate.
- **Keychain:** the tenant's own installer proves its key as it does now. Each Keychain item asks once ("Always Allow"). After that, upgrades through klug never ask: `klug update`, `install` and `migrate` ask the Mac login password once, at the terminal, and add each new build to its product's items (klug 0.4.0, [plans/klug-one-password.md](plans/klug-one-password.md)). Installed by hand, a build still asks once per item.
- **Privacy grants** (Accessibility, Input Monitoring and so on) are tied to the certificate, so they reset once. Pluck and Tatami need Accessibility granted again; klug says exactly which setting, and the registry records the move.
- **Order on the home Mac:** issei (one key, simplest), kludge, ermine, ply, pluck (with hoarder), tatami, yoink.
  - **Ply** goes after the simpler tenants because plyd holds the key while your shells run. Its hot-swap must keep your sessions (see "upgrades never disrupt").
  - **Yoink** is a password manager, so its key handling is reviewed before it is signed differently.
- **Old certificates** are removed only when you say so: `klug cleanup` (klug 0.5.0, [plans/klug-cleanup.md](plans/klug-cleanup.md)) removes them a week after the migrate, with the migrate backup, the scratch-store Keychain items and the old-folder links, after one question; `klug identity retire` removes just the certificates. Either keeps one while an installed binary is not yet signed by `klugutils-codesign`. `klug status`, `update` and `migrate` say when cleanup is due; nothing is ever removed on its own.
- **Each tenant's installer has to accept `SIGN_IDENTITY`.** That is a small change in each repo, made by that repo's own session during the mirror phase. For Yoink, klug supplies the install steps.

### 5. Tested here before going to work
- **`klug test [tenants]`** runs each tenant's own gates (fmt, clippy, tests, audit).
- **`klug contracts`** runs each tool's `--json` commands in a scratch HOME and checks them against the spec fixtures Pluck pins (`products/pluck/src/sources/testdata/*-spec-*`, among others). It replaces the hand checks done before each Pluck release.
- **When both pass**, klug tags the repo `klug-YYYY.MM.DD`. The work Mac only ever pulls such a tag.

### 6. Linux
- Checked 2026-11-14 on megabox and in a container; see docs/linux.md.
  - **Works today:** Ply and Ermine (once a Secret Service runs) and Yoink.
  - **Not yet:** Kludge, Issei and Pluck, which have no store key off macOS.
  - The shared decision, which Secret Service provider to use, is in docs/linux.md.
- Until then: klug itself is meant to work on Linux, with these differences:
  - no codesigning;
  - systemd user units where macOS uses LaunchAgents;
  - Secret Service where macOS uses the Keychain, if a tenant supports it.
- Each tenant gets `platforms` in klug.toml. Tatami is macOS only by design; the user plans their own Linux window manager to replace dwm.

## The rule: only installing and code layout change

The user (2026-11-14): "once proven i will use this to upgrade all of this. from mypersepective nothing should have changed other than install process and code organization".

So moving to klugutils must leave all of the following exactly as they were:
- command names and where they live (`~/.local/bin`, `/Applications/*.app`);
- versions: klug installs the same release tags the tools' own repos make;
- data and config dirs, and the files in them;
- Keychain items (service and account names);
- sockets, LaunchAgents and their labels;
- key bindings, menus and behaviour.

klug's first run on a Mac adopts what is installed; it doesn't reinstall it.

**Proof: `klug snapshot` and `klug verify`.** Before klug's first install on a Mac, `klug snapshot` records the visible surface. After the install, `klug verify` diffs against it and fails on any difference that isn't on the expected list. The snapshot records:
- each binary's path, `--version` and size;
- the `.app` bundles and their `CFBundleShortVersionString`;
- the LaunchAgent plists, by label;
- the socket paths;
- the config and data files, by path, mode and sha256 (store contents are never read);
- the Keychain items, by service and account only (`security dump-keychain` without `-d`; never a value).

**Expected differences:** the code signature (phase 3, a new certificate) and the binaries' own hashes (they are rebuilt).

**The one-time visible effects,** which the user is told about before phase 3 runs:
- the Keychain asks "Always Allow" once per item;
- Accessibility must be granted again for Pluck and Tatami.

They come from the certificate move, which is part of installing. Phase 3 can run later than phases 1–2, so klug works first with the six existing certificates.

**Not covered by this rule:** product changes the user asks for separately, such as Yoink 2.0.0's storage (docs/yoink-2.0.md). They ship as their own releases, before or after the move, never bundled into it.

## Phases

0. **Scaffold (done 2026-11-14):** this folder, `git init`, this plan, a draft `klug.toml`.
   - **Import done 2026-11-14:** the seven tenants were imported with `git subtree add` from the local clones, at ply v3.5.1, kludge v8.3.1, issei v3.1.0, tatami v1.3.6, ermine v3.2.0, yoink v1.0.0 and pluck v3.30.0. That is 1,496 commits and an 18 MB `.git`.
   - **Secret scan** (`products/kludge/scripts/secret-scan.sh`, which prints locations only, never values): 64 pattern hits (52 assignments, 5 JWTs, 4 `sk-` keys, 3 private keys). By path they are all tests, fixtures (including Kludge's test TLS keys) and masking or redaction code, the same files as in the original repos. Each value is still to be confirmed fake before anything is pushed.
   - **Mirror guard:** `scripts/hooks/pre-commit` (`core.hooksPath`) refuses a commit that touches `products/<t>` unless `KLUG_SYNC=1` is set or `<t>` is in klug.toml's `moved`. Tested: it refuses.
1. **Import.**
   - `git subtree add --prefix products/<t> <upstream> <pinned tag>` for the seven, with full history.
   - Scan the whole history for secrets before anything is pushed.
   - Create the private GitHub repo `dhishumb/klugutils` (**only once you say so**) and push.
   - A pre-commit hook refuses edits under `products/`, except subtree merges (`KLUG_SYNC=1`), so the mirror can't drift from the originals.
   - `klug sync [t]` pulls a tenant's newer tag into the mirror.
2. **klug and the registry.** `status`, `select`, `adopt`, `plan`, `install`, `history`.
   - **Built 2026-11-14** (`tools/klug` 0.2.0, plan `docs/klug-phase2.md`): 24 tests, audit clean, also `snapshot`, `verify` and `sync`.
   - **Live, read-only, on the home Mac:** status read all seven versions; adopt took six and refused yoink (0.1.0 against a pin of 1.0.0); plan is yoink only; snapshot has 41 entries and verify finds 0 failures.
   - **First real install, 2026-11-14:**
     - `klug snapshot` (41 entries), then `adopt` (6 tenants), then `install` (yoink 0.1.0 → 1.0.0 via cargo install, 37 s, build dir removed), then `status` (all seven `ok`).
     - `verify` flagged yoink's version change, the intended upgrade, and the binary's hash and size as expected. `~/.yoink` was unchanged. Yoink's core and desktop code is identical between v0.1.0 and v1.0.0.
     - The registry lives in `~/.klugutils`.
   - **Follow-ups:**
     - `verify` should treat a version change as expected when klug's own history records that install.
     - `~/.yoink/vault.yoink` is mode 644. Yoink 2.0.0 makes it 600, per the security baseline.
   - Adopt the home Mac's current installs.
   - `klug plan` must show nothing to do.
   - Then install one real tenant upgrade through klug from start to finish.
3. **One certificate.** Each session adds `SIGN_IDENTITY` to its installer. Then `klug identity create`, then move each tenant over in the order above, then the work Mac.
4. **Test hub.** `klug test` and `klug contracts`, plus the `klug-YYYY.MM.DD` tags.
5. **Work Mac:**
   - clone klugutils at a `klug-*` tag;
   - `klug select …`;
   - `klug identity create`;
   - `klug adopt`;
   - `klug install`.
6. **Move development into klugutils and retire the old repos.**
   - **When:** after phases 2–5 are done and two release rounds have gone through klug on both Macs with no fixes by hand.
   - **Order:** one tenant at a time, least active first: yoink, tatami, issei, ply, ermine, kludge, pluck.
   - **For each tenant:**
     1. Run a last `klug sync`.
     2. Move that tenant's Claude session to `klugutils/products/<t>`, carrying its memory folder over to the new path and updating any paths its memories name.
     3. Lift the mirror guard for that tenant.
     4. Point the old repo's README at klugutils, then `gh repo archive` it (only with your go-ahead; archiving keeps it readable).
     5. Keep the old local clone read-only for 30 days, then delete it when you say so.
   - **Finally:** retire Pluck's `upgrade-all.sh`, update installers that refer to their own repo paths, and move duplicated scripts into `shared/`.

### The new commands (klug 0.3.0, wave 3 of docs/plans/klug-migrate.md)
- `klug plan migrate [t...]`: every step of the migrate on this machine, read-only.
- `klug migrate [t...] [--allow-untagged]`: detect, preflight (a `klug-*` tag, each product's `build` from klug.toml, disk, the identity, a snapshot), copy recovery.pub, back up each old folder to `backups/migrate-<date>[-n]/<t>.tar`, run each `scripts/install.sh --migrate` (Issei, Kludge, Ermine, Yoink, Tatami, Ply, Pluck; stops at the first failure, a second run carries on), verify, clean up once every installed product is moved.
- `klug update [--fetch] [--dry-run]`: `--upgrade` for the installed products whose tree changed; never pulls.
- `klug install [t...]`: asks on an empty machine; a new product starts in `data/<t>`.
- `klug identity create | show | retire`, `klug backups [list | delete [name...]]`.

### One password per update (klug 0.4.0, docs/plans/klug-one-password.md)
- `klug update`, `install` and `migrate` on macOS ask "Login keychain password (usually your Mac login password; asked once so new builds can use their Keychain keys)" when the plan holds a product with Keychain items, checked by a write to the login keychain (klug 0.4.1: codesign's key, else an unchanged write to one of the run's items), three tries; Enter on the empty line skips. No prompt when stdin is not a terminal or under `KLUG_SCRATCH=1`.
- While the installers run, klug answers `"${KLUG_GRANT:-:}" <path> || true`, which each product's signing helper calls after a successful codesign: the path must be the product's (in `products/<t>`, where its binaries go, or its staging folder), signed with klugutils-codesign; klug adds the build's `cdhash:` to each of the product's items (klug.toml's `keychain`, `keychain_services`, `keychain_internet_creators`; never a `db-key-<hash>` account) whose access list trusts the build. An item that trusts only an older certificate (Pluck's Secrets) is named: it needs one Always Allow, once.
- In the same run, klugutils-codesign's key gets `codesign:` in its partition list, so codesign stops asking. `klug identity create` does it too.
- `klug grant --list`: each product's items and whether klug can grant them (attributes and access lists only).
- `klug grant --setup` (0.4.1): checks the password the same way and gives codesign's key `codesign:`; installs nothing.
- A failed install keeps its build folders for a retry; the next successful install removes them.

### Grant once (klug 0.6.0, docs/plans/grant-once.md)
- `klug privacy status [--json]` (macOS): for each product that needs a privacy grant (`privacy = ["accessibility"]` in klug.toml: Tatami and Pluck), whether its daemon says it holds the grant, whether launchd started it (a daemon a terminal started is checked against the terminal, so what it says is not its own), and what it is signed with. Trust is asked of the product, never read from `TCC.db` (which needs Full Disk Access): `tatami ping`, `pluck status` (Pluck 3.38.1). Exit 1 when an installed product is not trusted. An older build that says nothing about it is reported as unknown, with the last line its log said.
- `klug privacy fix [t...]`: for each untrusted one, first the cheap repair, a restart through launchd (`launchctl kickstart -k`); when it is still untrusted and a person is at the terminal, `tccutil reset Accessibility <that product's identifier>` (never a bare reset, which would drop every app's grant), a restart so the daemon raises macOS's own prompt, System Settings on the Accessibility pane, the exact click, and up to three minutes of asking the product until it says it is trusted. A bare binary's row may not reset (tatamid up to 1.9): then it says to remove it with − and add the binary with +. An app's row resets by its bundle id (klug tells LaunchServices about the app and resets again when tccutil can't find it), so an app never needs the file picker: Tatami from 1.10.0 is `Tatami.app` (klug.toml's `daemon`; `old_daemon` is the bare binary, checked while the app is not installed). The wait says how long is left every 30 s and that Ctrl+C is safe; Enter (the person switched it on) restarts the daemon through launchd so a fresh process asks macOS, as the work Mac needed on 2026-12-02, and the end of the wait does that once more before giving up. Once per Mac, when the bare binary an installer kept beside the old path is there, it says System Settings may still list it and that it is harmless.
- Ply (3.20.0, macOS; grant-once.md design 10) has no daemon that reports a grant: programs in its panes ask macOS as the process responsible for plyd. `klug privacy status` and the end of every run say once per Mac that Ply is the app Plyterm now (what to grant, and the old Plyterm, ply and plyd entries to remove with −, or `tccutil reset All com.dhishumb.plyterm`, Plyterm's only), and on every run whether each running plyd was started responsible for itself (the window's `plyd.started` beside the socket) or before that, with what makes its panes Plyterm's (its next restart). Nothing is reset. `klug check` counts a plyd started from inside Plyterm.app as Ply's (stale or not), and after a Ply restart the reopened app's plyd is the new one.
- `klug update`, `install` and `migrate` end with that check and, when something is untrusted, run the fix in the same run: an install that ends untrusted is not finished. The installers stop claiming the grant persists; they point at what klug and the product measure.
- `klug doctor [--login]`: what a restart breaks, checked where nothing checked before — the privacy grants, every agent klug.toml names started by launchd, a Ply session shown in more than one window (`ply ls --json`'s `windows_open`), and errors each product logged since boot. `--login` raises one notification per problem (`osascript`), naming the product and the fix, and writes them to `<root>/logs/login.log`; it is quiet when all is well. `klug doctor --install-agent` installs the LaunchAgent `dev.dhishumb.klug.login`, which runs it 60 s after each login (`--remove-agent`, `--agent-plist`).
- `scripts/rehearse-login.sh`: a login without logging out — every agent out and back in through launchd in login order, every app that was open reopened as LaunchServices does (twice for Ply), then `klug doctor --login`. It refuses while shells run under plyd unless `--yes`, never kills anything, and `--dry-run` only prints. docs/RELEASING.md requires it for a change to a daemon, an agent or an installer.
- Nothing runs under `KLUG_SCRATCH=1`: no launchctl, no `tccutil`, no notification, no agent.

## Risks
- **Moving certificates resets macOS privacy grants** once per tenant, and asks once per Keychain item. Each installer proves the key before swapping, and the old binary and old certificate stay until the new ones are proven.
- **The mirror could drift from the originals.** The pre-commit guard and `klug sync`'s check prevent it.
- **Ply sessions.** plyd's hot-swap must keep your shells. Ply is installed only through its own installer, never with plyd killed.
- **Yoink.** v1.0.0 was released 2026-11-14 from the last commit, desktop builds only: the Android APK failed because this Mac's `rust-objcopy` (llvm-tools) can't load `libLLVM.dylib`. The user's 11 uncommitted files (CSV import) aren't in it. Clippy on Rust 1.98 flags two `collapsible_if`s (vault.rs:219, cli.rs:134), left alone because cli.rs is in the user's work in progress.
- **Ermine.** Building it from source needs CEF. With `ERMINE_BUNDLE` unset, its installer builds the bundle itself (`cargo xtask bundle --release`), so klug needs no extra step.

## Decided
- **GitHub repo:** the user creates `dhishumb/klugutils` themselves; until then klugutils is a local folder only (2026-11-14).
- **Yoink:** imported at v1.0.0.
- **Yoink in Pluck:** "maybe add it to pluck as a part of the monorepo move" (the user). Pluck gets a Yoink entry during phase 6. Its shape (search the vault, copy a password into Pluck's secret clips that clear themselves, the master-password prompt) is to be designed with the user before building. Yoink's threat model says it never leaves the machine, and Pluck must keep that true.

## Open questions
- Linux: which tenants come first (see the Linux findings).
