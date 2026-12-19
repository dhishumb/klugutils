# Security

Ermine is Chromium (through CEF) with a Rust layer on top: keys, commands, the
`ermine://` pages, the RPC socket, downloads, userscripts. What keeps you safe on the web
is mostly Chromium's; what Ermine adds must not open holes around it.

## What Ermine does

- **Chromium's sandbox and site isolation.** Renderers run sandboxed, one site per
  process, so a bug in a page's JavaScript engine is a crashed tab rather than a
  compromised machine. Ermine checks this on every start (Seatbelt on macOS, namespaces
  and seccomp-bpf on Linux), logs `sandbox: ..., site isolation: ...` and shows both on
  `ermine://version`.
- **Staying on a current CEF.** Chromium ships security fixes about weekly. Every release
  starts with `cargo xtask cef-check`, and a newer CEF is released as its own Ermine patch
  release, smoke-tested like any other. `ermine://version` shows the CEF build date and
  warns once it is more than 30 days old.
- **Less to attack.** Device APIs Ermine has no UI for are off: WebUSB, WebHID, Web
  Serial and Web Bluetooth are not exposed to pages, and MIDI with sysex is denied without
  a prompt. So is Chromium's Local Network Access: a public https page's `fetch` to this
  computer or the local network fails at once; a navigation there (a link, or the
  redirect that ends a command-line tool's sign-in) is not affected. No remote-debugging port is opened. Web pages cannot frame or navigate to
  `ermine://`/`qute://` pages, as Chrome treats `chrome://`.
- **The JavaScript JIT, off where you choose.** `content.javascript.jit = false` runs
  JavaScript in V8's interpreter only (Chromium's per-site JIT setting, renderers start
  with `--jitless`), everywhere or per site with `[[pattern]]`; the JIT compilers are the
  most exploited part of every browser. It is on by default, since heavy web apps slow
  down without it; [CONFIG.md](CONFIG.md#the-javascript-jit) has the recipes.
- **Third-party cookies blocked.** The sites a page embeds (ad and analytics frames,
  scripts, pixels) get no cookies there, so they cannot follow you from site to site
  (`content.cookies.accept = "no-3rdparty"`, Chromium's own blocking, in private tabs
  too). A site whose sign-in needs them gets them on its pages by `[[pattern]]`;
  [CONFIG.md](CONFIG.md#third-party-cookies) has the recipe for Microsoft's web apps.
- **Tracking parameters taken out of links.** The click ids ad networks and mail
  campaigns add to links (`fbclid`, `gclid`, `msclkid`, ...) are removed from a page's
  or frame's URL before the request goes out (`content.tracking_params`, Brave's list),
  so the next site cannot tell where you came from by them.
- **Fingerprints disguised.** What a page reads to tell your browser from others (canvas
  and WebGL pixels, audio samples, the GPU's model, cores, memory, exact versions) comes
  with a little noise, the same for one site and different for every other site and every
  run, as Brave does (`content.fingerprinting`, `standard` by default, `strict` hides
  more). [Fingerprinting](#fingerprinting) below says what it covers and what not.
- **http:// pages tried over https first.** A page asked for as `http://` loads over
  `https://` when the server has it, and falls back to `http://` silently when it does
  not (`content.https_upgrade`, Chromium's HTTPS-Upgrades; local and intranet hosts are
  left alone).
- **Phishing and malware warnings.** A page on a list of known phishing and malware
  sites (malware-filter's phishing and URLhaus lists), a domain that imitates another
  (look-alike letters, mixed alphabets, one typo away from a well-known or often visited
  site), a page dressed as Microsoft's sign-in on a host that is not Microsoft's, and a
  page that copies a command and asks you to run it ("verify you are human") are stopped
  by a warning page, `ermine://warning`, with Go back, Continue once and Always allow.
  Everything is checked on your computer; no Safe Browsing service sees your pages. A
  page may write the clipboard only while you interact with it. Your organisation's own
  sign-in hosts go in `content.safety.signin_hosts`; Microsoft's are never warned about.
  [CONFIG.md](CONFIG.md#phishing-and-malware-warnings) has the details.
- **Saved passwords in the system's keychain, filled only when you ask.** A login you
  agree to save goes into the macOS Keychain or the Linux Secret Service, never into a
  file of Ermine's; it is filled into a page only when you press `<Ctrl-Shift-L>`, and
  only into a frame of exactly the origin it was saved for. [Saved
  passwords](#saved-passwords) below has the details.
- **An audit of Ermine's own layer** (below), with a test for every fix.

What that means in practice:

- your history, sessions and never-save list are encrypted (SQLCipher, the key in the
  Keychain or Secret Service; [Data at rest](#data-at-rest) below), and cookies with a key
  in your Keychain (macOS);
- your history, bookmarks, sessions, cookies and log are in a 0700 directory, every file
  in it 0600;
- Chromium's own background services (component updates, the clock check, Safe
  Browsing, translate, network prediction) send nothing: [What leaves your
  computer](#what-leaves-your-computer) lists every connection Ermine makes and every
  program it starts;
- logs keep an hour (errors a day) and no URL query, form value, typed text or
  clipboard text;
- the RPC socket is yours alone: 0600 in a 0700 directory, and a connection from another
  user is refused on both ends;
- the `ermine://` pages escape everything they show, and their action links work only
  from an `ermine://` page with a secret that changes every run;
- downloads land inside the directory you chose;
- userscript page dumps and editor files are readable by you only;
- block lists come over https;
- a warning page's buttons work only from that page in this run (the same secret), so a
  web page cannot press them or allow itself;
- the Entra ID sign-in headers go to the configured sign-in hosts over https, and to no
  other host.

## Your data on disk

Everything Ermine keeps is in its home directory (`~/.klugutils/data/ermine`, or
`ERMINE_DIR`): the
config, history, bookmarks, sessions, the log, saved-password exceptions, and Chromium's
profile under `cache/cef/` (cookies, site storage, the HTTP cache).

- **Yours alone.** Ermine runs with the umask 077, so what it and Chromium create is 0600
  (directories 0700), and at every start it takes group and other permissions off
  whatever it finds there (an older Ermine left 0755 directories and 0644 files; an
  executable userscript keeps its owner's execute bit). `cache/` is walked once, on a
  thread of its own, and marked with `cache/.private`. The programs Ermine starts for you
  (`:spawn`, userscripts, the editor, the file picker, `open`) get the umask you started
  Ermine with. The installer creates the home directory 0700.
- **Cookies encrypted.** Chromium encrypts cookie values (and the other secrets of its
  profile) with OSCrypt: the database keeps `encrypted_value` (`v10` and AES) and an
  empty `value`. On macOS the key is in your login Keychain, in Ermine's own item:
  service `dev.dhishumb.ermine`, account `cookies` (`cookies-` and the same 12 hex
  digits as the store key's account for another `ERMINE_DIR`), made by Chromium on the
  first start of 2.0.0. Until 1.18.2 Ermine ran
  Chromium with `--use-mock-keychain`, whose key is a fixed, public one: the cookies were
  encrypted in name only. On Linux the key is in the Secret Service (GNOME Keyring,
  KeePassXC), as the item "Chromium Safe Storage" (`application` = `chromium`, the item a
  Chromium of yours would share; the Secret Service gives its items to any program of
  your session anyway), and cookies are written as `v11`. Since 3.6.0 Ermine asks for it
  by name (`--password-store=gnome-libsecret`): Chromium chooses by desktop, and on any
  desktop that is not GNOME-like (dwm, i3, openbox) it took its fixed key instead (`v10`,
  the word `peanuts`), which protects nothing; that was every Linux install under a tiling
  window manager until 3.5.0. Cookies written under the fixed key still read after the
  switch and are rewritten under the new key as they change (verified on megabox). Without
  a Secret Service at a start, Chromium falls back to the fixed key for that run, and the
  cookies written under the Secret Service's key cannot be read then: Chromium drops them
  and you sign in again. A key in a file next to the profile would be no safer than the
  profile's 0600 mode, and CEF takes no key of its own, so there is nothing better to fall
  back to. A `--password-store` you pass to `ermine` yourself wins.
- **A locked keyring is never asked.** Asking a locked Secret Service for an item raises
  its unlock dialog, which grabs the keyboard and pointer. Before anything asks, Ermine
  reads the default collection's `Locked` property over D-Bus (a read never prompts). When
  it is locked, or there is no default keyring, the run keeps nothing: the store stays
  closed, saving logins is off, and Chromium gets a throwaway profile with
  `--password-store=basic`, so it asks nothing either: a fresh directory in
  `$XDG_RUNTIME_DIR` (a tmpfs, 0700), removed at quit, and the real profile is not opened;
  the statusbar says so in one line and names `ermine store unlock`, which asks for
  the password in the terminal. Chromium's fixed key on the real profile is not an option:
  it drops every cookie it cannot decrypt (verified on CEF 156: a cookie set under the
  keyring's key was gone after one `basic` run), while the throwaway run leaves them for
  the next unlocked start (verified the same way). CEF's empty `cache_path` (its
  "incognito" profile) does not do this: CEF 156 keeps the profile in
  `<root_cache_path>/Default` whatever `cache_path` says. While the browser runs, a `secret-tool` call is made only while
  the collection reads unlocked, and after one that failed or took a second or more,
  none until a restart: at most one dialog per start.
- **Not moved to a new Mac.** The cookie key lives in this Mac's Keychain. Copying
  `~/.ermine` to another Mac carries the config, bookmarks and sessions, but the copied
  profile's cookies cannot be decrypted there: Chromium drops them and you sign in again.
- **Test instances** (`ERMINE_TEST_BACKGROUND=1` or `ERMINE_TEST_MOCK_KEYCHAIN=1`) use
  the mock key (macOS) or the fixed key (Linux, `--password-store=basic`), so a test
  never reads or adds a Keychain or Secret Service item.

## Logs

`ermine.log` (a run started from a terminal, or wherever a launcher sends stderr) and
Chromium's `cache/cef/cef.log` are plain text, kept for an hour, with errors and panics
kept for a day so an overnight failure still leaves a trace: both are trimmed in place
when Ermine starts and every 5 minutes, and rotated copies (`ermine.log.1`,
`cef.log.old`) are deleted. A record is a stamped line with the unstamped lines after it
(a backtrace); a panic is first written as a stamped `ERROR panic:` line.

What a log line may hold: counts, ids, kinds, hosts and paths. Every URL in a line loses
its query, fragment and user name and password on the way (`https://u:p@a.example/x?code=1#t`
is logged as `https://a.example/x?…#…`), Chromium's lines too when they are trimmed. Not
logged at any level: what you type into a page, a prompt or the command line (commands
are logged by name), page titles and contents, a page's console messages (they stay in
DevTools; until 1.18.2 Chromium wrote them to `cef.log` with their source URL), form
values, cookies, request headers, the clipboard (a yank says what it copied in the
statusbar only), the usernames of saved logins, the arguments and output of spawned
programs and userscripts, and the login shell's environment.

## What leaves your computer

Measured with a net log (`--log-net-log`) on a fresh profile behind a local proxy that
forwards nothing, a local page open, from the start to a minute of idling. Ermine 1.18.2
contacted, within a second of starting: `update.googleapis.com` (Chromium's component
updater, twice, for 21 components), `clients2.google.com/time` (Chromium's clock check)
and `www.google.com/async/folae` (Chrome's "AI Mode" eligibility). 2.0.0 contacts none of
them; what remains are Ermine's own downloads, listed below, which you can turn off. The
one other entry in the log is Chromium's IPv6 reachability probe, a UDP `connect` to
`2001:4860:4860::8888`, which sends no packet.

Every request goes through `content.proxy` when one is set. Ermine's own downloads use
https only, also after a redirect, and send no cookies or stored credentials.

| What | Where to | When | What it carries | Asked for? |
|---|---|---|---|---|
| Pages and what they load | the sites | when you open them | the request, cookies by `content.cookies.*` (third-party cookies blocked) | yes |
| Phishing and malware lists (`content.safety.lists`) | `malware-filter.gitlab.io` (two lists), https | after the first page load when the copy in `safety-lists.dat` is older than a day, on a change of the setting | a GET with Chromium's user agent, no cookies, nothing about the pages you visit | on by default, and kept on: the lists are what stops a phishing page, and they are checked on your computer, so no page you visit is sent anywhere (Chromium's Safe Browsing, which asks Google, is off); `[]` turns them off |
| Chromium update check (`chromium.update_check.enabled`) | `versionhistory.googleapis.com`, https | 10 s after the first page load, then daily | the platform and the running Chromium version, in the query | off by default since 2.0.0 (on until 1.18.2): an update check is opt-in, and Ermine's releases follow Chromium's anyway (`cargo xtask cef-check`); `true` turns it on |
| Block lists (`content.blocking.*`) | `raw.githubusercontent.com`, `easylist.to` (the defaults), https | only on `:adblock-update` | a GET | yes |
| Chromium's component updater (`chromium.components.enabled`) | `update.googleapis.com` | at every start, only when on | component ids, Chromium version, OS | off by default since 2.0.0; on brings Widevine (DRM video) and the CRLSet |
| Chromium's other background services | nowhere: switched off (below) | | | |
| Start page icons | `https://HOST/favicon.ico` of the quickmarks, bookmarks and most visited sites | each time `ermine://start` opens | a GET, no referrer, the site's cookies blocked as third-party | implicit; https sites only since 2.0.0 |
| Spell-check dictionaries (Linux) | Chromium's dictionary server (`redirector.gvt1.com`) | once per language you name in `spellcheck.languages` | the dictionary's name | yes (since 2.0.0 not for languages Ermine guessed) |
| Entra ID sign-in (macOS, `auth.entra.*`) | the macOS Enterprise SSO extension (local XPC); its headers to the `auth.entra.authorities` hosts only, https, not past a redirect | a navigation to one of those hosts | the device and sign-in headers the extension returns | on by default; only for those hosts |
| HTTP sign-in (401/407) | the server or proxy that asked | when it asks | the user name and password you type; from netrc only for a `machine` it names, and to a server only over https or on this machine (since 2.0.0; `default` entries answer no one) | yes (`auth.netrc.enabled`) |
| Kerberos / Negotiate (`auth.kerberos.*`) | hosts on `server_allowlist`; delegation only to `delegate_allowlist` | when such a host asks | a Kerberos ticket | empty lists by default: nothing |
| Client certificates (`auth.client_cert.*`) | the server that asked | when it asks | the certificate you pick (`ask` by default) | yes |
| Downloads | the site; the file to your download directory | when you download | | yes |
| Clipboard | the system clipboard | `yank`, a hint's yank, caret mode's `yank selection`, `completion-item-yank`, `prompt-yank`; read for `{clipboard}`/`{primary}` and `pp`/`Pp`/`wp` | what you yanked | yes; a page writes it only during your interaction with it (`content.safety.clipboard`; `clip.js` reports a write's length, never its text) |
| RPC socket (`docs/RPC.md`) | `$XDG_RUNTIME_DIR` (else `$TMPDIR`, `/tmp`) `/ermine-<uid>/<hash>.sock`, 0600 in a 0700 directory | while Ermine runs | everything a script asks for (it drives Ermine) | programs of your user only: the peer's uid is checked on both ends |
| Notifications | none of Ermine's own; a page's through Chromium | when a page shows one | the page's text | `content.notifications.enabled` (`ask`) |
| AppleScript, Accessibility | none sent; Ermine only receives the system's "open URL" and "open file" Apple Events | | | |

Programs Ermine starts, and what they get. None gets a password or token in its
arguments, where `ps` shows it to every user; each gets Ermine's environment (what your
session holds, as a shell would pass it) without Ermine's test knobs, and the umask you
started Ermine with.

| Program | When | Arguments | Environment, input |
|---|---|---|---|
| your editor (`editor.command`) | `edit-text`, `edit-url`, `cmd-edit`, `config-edit` | the editor and a 0600 file in `~/.ermine/runtime/` | `PATH` with the login shell's; stdin empty |
| userscripts | `:spawn -u`, hint target `userscript` | the script and your arguments | `QUTE_*` (qutebrowser's: the URL, the title, the selected text, for hints the element's text and HTML, paths of 0600 page dumps); stdin empty |
| `:spawn` | when you run it | as you typed it; `{url}` without the URL's password (`{url:password}` names it on purpose), `{clipboard}` when you use it | stdin empty |
| hint target `spawn` | when you follow a hint with it | the link's URL without its password | stdin empty |
| `secret-tool` (Linux) | saving, filling, deleting a login | the site and the user name | the password on stdin, never in the arguments |
| the Keychain (macOS) | the same | none: Security.framework, no `security` command | |
| `open` / `xdg-open` | opening a download, the fallback editor | the file's path | |
| `$SHELL -lic` | once at start, only when `VISUAL` and `EDITOR` are unset (a Dock start) | a fixed `printf` of `VISUAL`, `EDITOR`, `PATH` | its own session, killed after 5 s |
| `defaults` / `gsettings`, `ps` (macOS) | at start (the colour scheme), the sandbox check | fixed | |
| `startup` entries, `ermine-extras` | once the first tab exists; `ermine-extras` at the first `:jump`, `:pr` or `:term` (it exits after 10 minutes without one) | as configured | `ERMINE_DIR`, `ERMINE_RPC_SOCKET`; ermine-extras runs `gh` for `:pr` and `:term` (GitHub, with `gh`'s own login) |
| the file picker (`fileselect.*`) | an upload with `fileselect.handler = external` | the picker and a new 0600 file in `~/.ermine/runtime/` (in a shared `/tmp` until 1.18.2) | |

Files Ermine writes outside its home directory: downloads (your download directory),
`:screenshot FILE` (the file you name) and the RPC socket's directory. Nothing else.

### Chromium switches and preferences

What keeps Chromium's own services from calling out (`crates/ermine-app/src/early.rs`,
`site_settings.rs`):

- Switches: `--disable-background-networking` (variations, component and extension
  updates, Safe Browsing list updates and the Chrome layer's other startup fetches),
  `--disable-component-update` and `--component-updater=url-source=http://127.0.0.1:9/`
  (unless `chromium.components.enabled`: the components Chromium asks for on demand go to
  a port nothing listens on), `--disable-domain-reliability` (network error reports),
  `--disable-client-side-phishing-detection` (Chromium's classifier and its model),
  `--disable-breakpad` (no crash dumps; CEF ships no crash reporter configuration, so
  none was ever uploaded), `--disable-sync`, `--no-first-run`,
  `--no-default-browser-check`, `--disable-default-apps`, `--no-pings` (unless
  `content.hyperlink_auditing`), `--disable-stack-profiler`.
- Features off (`--disable-features`): `NetworkTimeServiceQuerying` (the clock check),
  `AimEnabled`, `AimServerEligibilityEnabled`, `AimServerRequestOnStartupEnabled` ("AI
  Mode"), `PreconnectToSearch`, `OptimizationHints`, `OptimizationTargetPrediction`,
  `Translate`, `MediaRouter`, `DialMediaRouteProvider`, `CastMediaRouteProvider`
  (casting, which searches the local network), `AutofillServerCommunication`, and the
  ones Ermine turns off for memory (`EnableHangWatcher`, ...; PERFORMANCE.md).
- Preferences, set at every start: `safebrowsing.enabled` and `safebrowsing.enhanced`
  off (Chromium's Safe Browsing; Ermine's own `content.safety` checks pages on your
  computer), `net.network_prediction_options` = never (DNS prefetch and preconnects),
  `search.suggest_enabled`, `alternate_error_pages.enabled`,
  `spellcheck.use_spelling_service` (Google's online spell checking),
  `url_keyed_anonymized_data_collection.enabled`, `translate.enabled`,
  `media_router.enable_media_router`, `credentials_enable_service` (Chromium's password
  manager), `autofill.profile_enabled`, `autofill.credit_card_enabled`, all off.
- Not set: `--use-mock-keychain` and `--password-store=basic` (tests only). Linux passes
  `--password-store=gnome-libsecret` (the cookie key in the Secret Service, above).

What turning the component updater off costs: Widevine is not downloaded, so DRM video
does not play, and the certificate revocation list (CRLSet), Certificate Transparency's
log list and the other components stay as Chromium was built, which is as fresh as
Ermine's CEF. `chromium.components.enabled = true` brings them back.

## Dependencies

`scripts/audit.sh` (`cargo audit --deny warnings`) is a release gate: no RustSec
vulnerability and no unmaintained, unsound or yanked crate but the ones
`.cargo/audit.toml` keeps, each with its reason there and here. 2.0.0 went from 466 crates
with one warning (`ttf-parser`, unmaintained, pulled in by winit's Wayland decorations,
which Ermine never used: it runs on X11, and on Wayland through XWayland) to 497 crates
(the store's SQLCipher and `age` added) with 0 vulnerabilities and two warnings kept:

| Advisory | Crate | Why it stays |
|---|---|---|
| RUSTSEC-2026-0374 | `basic-toml` 0.1.10, unmaintained | parses `age`'s `i18n.toml` inside `age`'s localisation macros at compile time only (`i18n-config`); it is not in Ermine's binary. No `age` feature drops it, and `age` 0.12 keeps it and adds a vulnerable `crypto-bigint` (RUSTSEC-2026-0387) |
| RUSTSEC-2026-0173 | `proc-macro-error2` 2.0.1, unmaintained | the error reporting of `age` 0.11's `i18n-embed-fl` macro, compile time only; not in the binary |

Bundled C code: SQLCipher 4.19.0 on SQLite 3.53.4, the amalgamation in
`sqlcipher-src` 419.0.6 (`rusqlite`'s `bundled-sqlcipher`), with CommonCrypto on macOS and
the system's libcrypto on Linux; Ermine has no `vendor/` directory. Chromium is the larger
part: `cargo xtask cef-check` compares the CEF in use with the newest CEF build and
Chrome's stable releases at every release (`RELEASING.md`).

## Fingerprinting

`content.fingerprinting` ([CONFIG.md](CONFIG.md#fingerprinting) has the table per level)
is a script that runs first in every document, frames of other sites included, and
replaces the functions a fingerprinting script reads with versions that add noise to what
they return. Its noise depends on a key that is new at every start (and per private
tab) and on the site of the page in the tab, so the same site sees the same values
during a run and no two sites see the same ones. Cover Your Tracks
(coveryourtracks.eff.org) reports "your browser has a randomized fingerprint" with it, "a
unique fingerprint" without; browserleaks.com's canvas signature changes with the site
and the run and stays put on reloads.

Covered: canvas readback (`toDataURL`, `toBlob`, `getImageData`, also through an
`OffscreenCanvas` and through another frame's functions), WebGL `readPixels` and the
unmasked vendor and renderer, Web Audio samples and analyser data, the number of cores,
the device memory, the high-entropy client hints read from JavaScript, and in `strict`
the screen, the battery and the media device list.

Not covered:

- **Workers.** The script runs in documents only: in a dedicated, shared or service
  worker, `navigator.hardwareConcurrency` and an `OffscreenCanvas` give real values.
  Covering them would mean attaching to every worker before it starts, which holds each
  worker until DevTools answers.
- **Fonts.** The installed fonts can be measured through text widths
  (`measureText`, element sizes); nothing changes them.
- **WebGL's other parameters, WebGPU, CSS media queries** (`device-width`,
  `color-gamut`), `matchMedia`, and the HTTP client hints a site asks for with
  `Accept-CH` (they carry the full version).
- **Detection.** A script can tell the functions were replaced: a function of this page
  read through another frame's `Function.prototype.toString` shows no name, and the
  noise can be found by drawing a known picture. It learns that the browser disguises
  itself, not who you are. Ermine's own page code (hints, caret mode, scrolling, the
  insert-mode, sign-in and password scripts) runs in an isolated world since 1.17.0: a
  page sees none of its globals or the tags on frame elements, and cannot call or
  replace it. What a page can still see: the hint labels while hints are shown (they are
  in the page's DOM), a user stylesheet's `<style>` element, and the clipboard guard,
  whose replaced functions look like the browser's own but behave as the guard does.
- **Sites.** The site a key belongs to is worked out without the public-suffix list (too
  big to put in every document): the last two labels of the host, three under a
  country's second-level names (`example.co.uk`) and under common hosting domains
  (`alice.github.io`). Two sites under a hosting domain that list does not know share
  their noise.

## Data at rest

**The store.** Since 2.0 your browsing history, your sessions and the sites you said
never to save a password for are in one encrypted file, `~/.ermine/store.db`: SQLCipher 4
(AES-256 with an HMAC on every page, its WAL encrypted too), opened with a random 32-byte
key, never with a password. On macOS SQLCipher uses Apple's CommonCrypto (no OpenSSL in
Ermine's process); on Linux the system's libcrypto. Without the key the file is noise: it
does not even start with SQLite's header. At the first start of 2.0, Ermine copies a plain
`history.sqlite` and `sessions/*.toml` into it (`sqlcipher_export`, then an integrity check
and the row counts, then the copy opened with the key read back from the keychain), and
only then deletes the plain files with their `-wal`/`-shm`; a crash halfway leaves the
plain file and the next start finishes. The log says how many visits and sessions moved,
never which.

**The key** is a generic password in your login keychain, service `dev.dhishumb.ermine`,
account `db-key` for your own directory (`~/.ermine` or `~/.klugutils/data/ermine`; any other
home directory, and any named through `ERMINE_DIR=...`, has its own account `db-key-` plus
12 hex digits of the directory's hash). On Linux it is an item of the Secret
Service (`secret-tool`, attributes `service` and `account`). There is no key file. The login
keychain is never synced to iCloud, and macOS asks before it gives the item to another
program. Without a readable key (no keychain, a locked one, an item that does not open
the store) the store stays closed: history and sessions are off for the run, the
statusbar and `ermine://history` say why and how to restore it, and Ermine never writes a
plain-text history instead or makes a new key over an existing store.

**macOS asks once per new build, at install time, when installed by hand.** Ermine has no
Apple team ID, so the Keychain ties its items to each build's code hash: the first read by
a new version shows "ermine wants to use your confidential information stored in
dev.dhishumb.ermine" ("Always Allow" asks for your login password), per build when
installed by hand. `klug update` (klugutils' klug 0.4) asks your login password once per
update and, when `install.sh` has signed the bundle (`"${KLUG_GRANT:-:}"`), adds the new
build's code hash to the store key, the cookie key and every saved login (creator `ErMn`)
whose access list trusts it, so the update shows no dialog. An item that trusts only the
old `ermine-codesign` certificate (one made by a build it signed) needs one Always Allow
from a `klugutils-codesign` build first; klug names it, and grants it from then on. Two
items are read: the store
key (`db-key`) and Chromium's cookie key (`cookies`). `install.sh` reads both with the new
build, in the foreground (`ermine store unlock`), before it touches a running Ermine, so
the dialogs, if any, come then: up to two per upgrade, none on the upgrade from 1.x (2.0
makes both items, and the maker needs no dialog). The browser itself never shows the store's dialog: its first
read, before Chromium starts, has dialogs turned off and bounded to 3 s, so a build the
Keychain does not trust yet opens with its store closed and the statusbar says `run in a
terminal: ermine store unlock`. An `ermine store` command run without a terminal (another
tool's call) never shows it either. Started from a terminal, Ermine reads the key there,
where a dialog has someone in front of it, and hands it to the detached browser through a
pipe (`ERMINE_KEY_FD` names the descriptor, never the key); `:restart` hands its key on the
same way, so a relaunch needs no read of its own. The installer signs Ermine with its own
self-signed identity, `ermine-codesign`, whose private key only `codesign` may use
(imported with `-T /usr/bin/codesign`, never `-A`): the Keychain trusts what that identity
signs, so no other program may sign with it.

**An upgrade never leaves you worse off.** `install.sh` stages the new bundle next to the
installed one and signs it there; the new build must read (or, on a first install, make)
the store key before anything else happens, and it tries the migration of a 1.x history on
an encrypted copy and prints what it will move (`dry run: history.sqlite (N visits, M
pages), K sessions -> store.db`). A build that cannot read the key replaces nothing: the
running Ermine keeps running. Only then is a running Ermine asked to save its windows and
quit (a 1.x Ermine saves them as a session file, which 2.0 moves into the store at its
start; a 2.x one into the store, which the new build has just proved it reads). The old
bundle is kept aside until the new Ermine answers over RPC that its store is open; if it
does not, the installer quits it, puts the old bundle back and starts the old Ermine on
the same windows. Before a migration moves plain files in and deletes them, Ermine keeps
what it moves, encrypted with the store's key, as `store.db.pre-<version>` (0600; the two
newest stay): renamed over `store.db` it is the store as that migration made it. No plain
copy is kept.

**Chromium's own history.** Chromium keeps a history database of its own in the profile
(`cache/cef/default/History`, plain SQLite), which Ermine never used. 2.0 turns it off
(`history.saving_disabled`) and deletes it, with `Top Sites`, `Visited Links`, `Favicons`,
`Network Action Predictor` and `Shortcuts`, at every start, so what earlier versions let
Chromium record is gone too. The profile still holds Chromium's HTTP cache (whose entries
name the URLs they came from), its cookies and site storage.

**What stays plain text**, and why: `config.toml` and `autoconfig.toml` (your settings,
which you edit), `bookmarks.toml` and `quickmarks` (you edit them too, and other tools
read them in qutebrowser's formats), the block and phishing lists (public data) and the
log. All of them are in the 0700 home directory.

### Moving to a new Mac

Migration Assistant carries the login keychain across, and with it the key. A Mac set up
afresh does not have it, and the store would not open. Two ways out, both from a terminal
with Ermine quit:

- `ermine store export FILE` on the old Mac writes a copy of the store encrypted with a
  passphrase you type (at least 12 characters, asked twice; SQLCipher's PBKDF2-HMAC-SHA512).
  Copy `FILE` across and run `ermine store import FILE` there: it asks for the passphrase,
  checks the copy and re-encrypts it under the new Mac's own key. A store already there is
  kept aside as `store.db.before-import-<date>` (with `--replace` when it has data).
- With a recovery key (`pluck recovery create`), Ermine seals its key to the recovery
  key's public half at every start (`~/.ermine/db-key.age`; `ermine store seal --check`
  says whether it is current). Copy the home directory across and run `ermine store
  recover`, then type the recovery secret (`AGE-SECRET-KEY-1...`): it puts the key into
  the new Mac's keychain once it has proved the key opens the store.

The passphrase and the recovery secret are read from the terminal with echo off, or from
one line of standard input; never from the command line or the environment.

What does **not** move: the Chromium profile (`cache/`): cookies and site sign-ins, site
storage, permissions. Neither the export nor the recovery key covers it, and copying
`cache/` to another Mac is not supported; sign in to your sites again there. Saved
passwords live in the keychain (or the Secret Service) and move with it, not with
Ermine's export. Your settings, bookmarks and quickmarks are plain files: copy them.

## Saved passwords

Ermine saves and fills logins itself (`passwords.save`, `:password-fill`,
`ermine://passwords`; the [guide](GUIDE.md#passwords) says how to use it).

**What is stored where.** A login is an origin (the scheme, host and port of the
document the form was in, `https://example.com`, as Chrome keys its logins), a username
and a password. All three go into the operating system's secret store, nothing into
Ermine's home directory:

- macOS: an internet password in your default keychain (the login keychain), named
  "Ermine: HOST", with the host, protocol, port and username as its attributes and
  Ermine's creator code `ErMn`; Ermine only ever looks at items with that code. The
  Keychain encrypts it with your login password. Other programs can ask the Keychain
  for it like for any item: macOS asks you before it hands an item to a program other
  than the one that saved it, and "Always Allow" there lets that program read it from
  then on. Keychain Access shows and deletes these items too.
- Linux: an item of the Secret Service (GNOME Keyring, KWallet) with the attributes
  `application=ermine`, `ermine-origin` and `ermine-user`, through `secret-tool` from
  libsecret, which takes the password on its standard input (never on a command line,
  where `ps` would show it). The Secret Service hands its items to any program of your
  desktop session that asks, as it does for every other application's; Seahorse
  (Passwords and Keys) shows and deletes them. Without `secret-tool` or a running
  Secret Service, saving is off and the statusbar and `ermine://passwords` say what to
  install.

The origins you answered `N` (never) for are kept in the encrypted store (below; a
`passwords-never` file in the home directory before 2.0).

**When Ermine offers to save.** After a form with a filled password field is submitted,
or after a click or Enter in a form-less login is followed by a request or by leaving the
page. Never in a private tab, never on an `http://` page of another machine (the
password just went over the network unencrypted; a statusbar note says so; `http://`
on `localhost` and loopback addresses is fine), never where `passwords.save` is false or
for a site on the never list. A username that is saved with another password asks to
update it.

**The origin rule.** The page script that notices a sign-in sends the browser one fixed
message (`__ermine:KEY:pw:submitted`) and nothing else; it runs in Ermine's isolated
world, so the page cannot read what it holds, and KEY is a secret of the run, so the page
cannot send the message itself. Ermine then asks each document of the tab, through
DevTools, for what was submitted, and takes the document's origin from the browser
process (CEF's address of the main frame, or `Target.getTargetInfo` for a frame of
another site), never from the page. Were the message faked anyway, it would get at most a
prompt to save the page's own form under its own origin. Filling looks for the focused login
field (else the page's form, else a frame's), takes that frame's origin from the browser
the same way, offers only logins saved for exactly that origin (`https://example.com`
does not fill `https://login.example.com`, nor `http://example.com`, nor a frame of
`example.com` in another site's page with another site's login), and the fill itself
checks the document's origin once more in the same step that sets the fields, so a frame
that navigated away in between gets nothing.

**No autofill.** Nothing is filled when a page loads: a password reaches a page only when
you press the key (`<Ctrl-Shift-L>`, `:password-fill`), so an invisible form cannot
collect it. A login whose page you visit is not even looked up until then.

**Nothing secret in logs, console messages or RPC.** The page script's message carries
no values; the password travels from the page to the browser as the answer to a DevTools
call and back into a page as a DevTools call, and Ermine logs neither. The log keeps the
text of keys out at every level while you type into a page or a prompt (insert,
passthrough and prompt modes show `<text>`; bindings and named keys stay visible), and
the key latency lines no longer carry key codes of characters. Statusbar messages and
RPC events name the site and the username, never the password; `ermine://passwords`
lists origins and usernames only, and its delete links work like the bookmark page's
(only from that page, with this run's secret). `RUST_LOG=ermine=trace` was checked by
the smoke test: a password typed into a field and saved and filled appears nowhere in
the log.

**Limits.** A login in a frame of a different origin but the same site (a
`login.example.com` frame in an `example.com` page) is neither saved nor filled: such a
frame shares the page's process and has no DevTools session of its own, and the page's
document may not look into it. A form
inside a shadow root is seen through its button's click, not its submit event. A
password that a page reads from the field is the page's: filling it into the right
origin is what Ermine can promise, not what that origin does with it.

## Reporting a problem

The repository is private: open an issue in `dhishumb/ermine`, or tell the maintainer
directly if you would rather not write it down where others with access can read it.
Please say what you did, what happened, and the Ermine version (`ermine --version`,
`ermine://version`). A problem in Chromium itself is fixed by the next CEF update; say so
if you know it is one.

## Audit of Ermine's own layer

Item 5 of `docs/plans/security-hardening.md`, done for 1.1.x. Each row says what was
checked and the commit that fixed what was found.

| Area | Status | Commit |
|---|---|---|
| CEF update routine (`cargo xtask cef-check`, build date on `ermine://version`) | added | d91371d |
| Sandbox (macOS Seatbelt; Linux namespaces + seccomp-bpf) and site isolation | checked on, now verified at startup | 8739bf8 |
| Web Bluetooth request froze the browser (macOS); MIDI sysex hung | fixed: device APIs off, sysex denied | 513c4c3 |
| Web pages could frame and navigate to `ermine://` pages | fixed: display-isolated schemes | 513c4c3 |
| Remote-debugging port, `file://` reading other files | checked, none / refused | |
| RPC socket: directory 0700, socket 0600, no TCP | checked, as described | |
| RPC socket: peer uid refused unless it is ours (both ends) | fixed | 89e6496 |
| `ermine://` pages: HTML escaping of every value | fixed (a quickmark name could carry markup; `javascript:`/`data:` bookmarks were links) | 2d3e8e2 |
| `ermine://` action token: per run, 128 bits from the OS, constant-time compare, `ermine://` frames only | fixed (was hashed from the clock) | 2d3e8e2 |
| `ermine://` actions: one allowed command, no `;;` smuggled in through a bookmark URL or folder | fixed | 2d3e8e2 |
| `ermine://` scheme handler: no file access, no path traversal | checked (pages are rendered from memory by name) | |
| Markdown help pages: raw HTML escaped, links only to http(s), mailto, `ermine://`, relative | fixed | 445d0ab |
| Downloads: suggested names stay inside the directory; created directories 0700 | fixed | 321525e |
| Userscripts and editor: FIFO, page dumps and editor files 0600 in a 0700 directory | fixed (dumps and editor files were in `/tmp`) | 8b33588 |
| Userscripts: `QUTE_*` carries no cookies or passwords; `:spawn` runs no shell | checked | |
| Hint target `spawn`: a link's URL cannot add a command | fixed | d4f5cf4 |
| Home directory (`~/.ermine`: history, bookmarks, sessions, log) 0700 | fixed (was 0755 with 0644 files) | a4a2775 |
| Greasemonkey: scripts never run on `ermine://` pages; `@require` reads only `greasemonkey/requires/` | fixed | 3a2cb12 |
| Greasemonkey: `@include`/`@match`/`@exclude` matching | checked (globs keep Greasemonkey's meaning: `*` matches anything) | |
| Block lists: https only (or a local file), also after redirects | fixed | 0233cdb, d406dbd |
| Entra ID: headers only for the configured hosts, over https, not past a redirect | fixed | 325a92c |
| Config, sessions, bookmarks, importers: no panics on hostile input | checked, regression tests added | 2bf6ec7 |
| Fuzzing (`fuzz/`, cargo-fuzz, 10 minutes per target): key strings, command lines, config and URL patterns, bookmarks and importers, Markdown, RPC lines, sessions | fixed: `<Shift-?>` bindings never fired, deep Markdown overflowed the stack, a deeply nested bookmark import ran out of memory and a deep folder in bookmarks.toml took seconds, 50,000 bookmarks took seconds to load | 39ff18a, 988f090, 8f70d4f, c25bb6b |
| JSON and Markdown viewers: HTML rendered in Rust into the web page's own origin (never an `ermine://` page), every value escaped, links only http(s) (JSON) or the help pages' safe schemes (Markdown), nesting and size bounded, no page script needed | added, fuzzed (`json_view`) | d514dd0 |
| `ermine URL` hand-off, Apple Events, `instance.open` | checked (same user only; action URLs refused without the token) | |
| Security pass of 2.0.0 (pluck's baseline): cookies under the mock Keychain key, files 0644, logs with URL queries, typed command lines, clipboard text and page console output, kept forever (`cef.log`) or until the next start | fixed: Keychain key, umask 077 and tightening, redaction, one-hour retention | sec-rest |
| Chromium calling Google unasked (component updater, network time, "AI Mode", preconnects) | fixed: switched off, measured with a net log | sec-rest |
| netrc `default` entry answered every site's 401, also over http | fixed: named machines only, https or loopback | sec-rest |
| File picker's temp file in a shared `/tmp` (predictable, no `O_EXCL`) | fixed: 0600 `O_EXCL` file in `~/.ermine/runtime/` | sec-rest |
| `{url}` and hint `spawn` put a URL's password into argv | fixed: without the password (as qutebrowser) | sec-rest |
| Secret scan of the whole history (`git log -p --all`: keys, tokens, PEM blocks, passwords) | checked: only fake test values | |
