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
  a prompt. No remote-debugging port is opened. Web pages cannot frame or navigate to
  `ermine://`/`qute://` pages, as Chrome treats `chrome://`.
- **The JavaScript JIT, off where you choose.** `content.javascript.jit = false` runs
  JavaScript in V8's interpreter only (Chromium's per-site JIT setting, renderers start
  with `--jitless`), everywhere or per site with `[[pattern]]`; the JIT compilers are the
  most exploited part of every browser. It is on by default, since heavy web apps slow
  down without it; [CONFIG.md](CONFIG.md#the-javascript-jit) has the recipes.
- **Third-party cookies blocked.** The sites a page embeds (ad and analytics frames,
  scripts, pixels) get no cookies there, so they cannot follow you from site to site
  (`content.cookies.accept = "no-3rdparty"`, Chromium's own blocking, in private windows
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
  Keychain or Secret Service; [Data at rest](#data-at-rest) below), and they, bookmarks
  and the log are in a 0700 directory;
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

## Fingerprinting

`content.fingerprinting` ([CONFIG.md](CONFIG.md#fingerprinting) has the table per level)
is a script that runs first in every document, frames of other sites included, and
replaces the functions a fingerprinting script reads with versions that add noise to what
they return. Its noise depends on a key that is new at every start (and per private
window) and on the site of the page in the tab, so the same site sees the same values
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
account `db-key` (any other home directory, such as `ERMINE_DIR=...`, has its own account
`db-key-` plus 12 hex digits of the directory's hash). On Linux it is an item of the Secret
Service (`secret-tool`, attributes `service` and `account`). There is no key file. The login
keychain is never synced to iCloud, and macOS asks before it gives the item to another
program. Without a readable key (no keychain, a locked one, an item that does not open
the store) the store stays closed: history and sessions are off for the run, the
statusbar and `ermine://history` say why and how to restore it, and Ermine never writes a
plain-text history instead or makes a new key over an existing store.

**macOS asks once per new build.** Ermine has no Apple team ID, so the Keychain ties the
item to each build's code hash: the first read by a new version shows "ermine wants to use
your confidential information" ("Always Allow" asks for your login password). `install.sh`
does that read right after installing (`ermine store unlock`), so the dialog comes then
and not at the browser's start; an `ermine store` command run without a terminal (another
tool's call) never shows the dialog and says to run `ermine store unlock` instead. The
installer signs Ermine with its own self-signed identity, `ermine-codesign`, whose private
key only `codesign` may use (imported with `-T /usr/bin/codesign`, never `-A`): the
Keychain trusts what that identity signs, so no other program may sign with it.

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
page. Never in a private window, never on an `http://` page of another machine (the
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
