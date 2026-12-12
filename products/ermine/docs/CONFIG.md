# Configuring Ermine

Everything is optional; Ermine runs with qutebrowser's defaults. Settings keep
qutebrowser's names, types and values ([SETTINGS.md](reference/SETTINGS.md) lists all of
them; `:help NAME` shows one in the browser). Three places list every setting, so none
is forgotten: `config.example.toml` next to your `config.toml` (each one commented out at
its default with a line about it, ready to copy), `ermine://settings` (with the value in
effect) and SETTINGS.md.

## The files

| File | Who writes it | What |
|---|---|---|
| `~/.ermine/config.toml` | you | your settings, bindings, per-site overrides, startup scripts. Ermine writes it once, as a file of commented-out examples, when there is none (or only the one-line header Ermine wrote before 1.8.0). A `config.toml` of yours without the plugin section gets that section once (1.14.1), every line a comment, above your first `[table]`; deleted, it stays deleted. Nothing else is ever changed. |
| `~/.ermine/autoconfig.toml` | Ermine | what `:set` and `:bind` change, loaded after `config.toml` |
| `~/.ermine/config.example.toml` | Ermine | every setting Ermine accepts: first the `config.toml` this Ermine would write for a new user, then every setting commented out at its default with a one-line description, grouped by section (generated from the settings table, so a new setting is always there), and last the qutebrowser settings Ermine accepts but ignores. Rewritten at start when it differs from what this version writes. Never read: copy what you want from it into `config.toml`. |
| `~/.ermine/extras.toml` | you | the settings of the bundled `ermine-extras` (`:jump`, `:pr`, `:term`). Ermine writes it once, every key commented out at its default, when there is none. |

`ERMINE_DIR` moves the whole directory. A value is looked up in this order: `:set -t`
(this run only), `autoconfig.toml`, `config.toml`, the default. So a `:set` wins over
`config.toml` until you `:config-unset` it. `:config-edit` (`<Meta-,>`, Linux `<Ctrl-Alt-,>`)
opens `config.toml` in your editor and reloads it when you save; `:config-source` reloads
by hand.

A setting with a wrong name or value is skipped with a warning at startup; the rest of the
file applies. A file that is not valid TOML is not applied at all.
`ermine --check-config` lists every problem without starting the browser.

## Writing settings

Dotted keys and nested tables mean the same thing:

```toml
"tabs.position" = "bottom"

[tabs]
position = "bottom"
show = "multiple"

[tabs.new_position]
unrelated = "last"
```

| Type in SETTINGS.md | TOML |
|---|---|
| `Bool` | `true`, `false` |
| `Int`, `Float` | `3`, `0.55` |
| `String` and the named types (`Position`, `FuzzyUrl`, ...) | `"top"` |
| `Perc` | `"110%"` |
| `List of ...`, `FlagList`, `ShellCommand` | `["a", "b"]` |
| `Dict of ...` | a table: `[url.searchengines]` with `key = "value"` lines |
| may be `null` | `"null"` unsets it |

A dict setting is replaced as a whole: `[aliases]` with one entry drops the default aliases
unless you list them too.

## Changing settings at runtime

| Command | Does |
|---|---|
| `:set tabs.position bottom` | set and save to `autoconfig.toml` |
| `:set -t tabs.position bottom` | set for this run only |
| `:set tabs.position?` | show the value |
| `:set tabs.wrap!` | toggle a boolean |
| `:set -u '*://*.example.org/*' content.images false` | set for matching sites |
| `:config-cycle tabs.position top bottom` | step through values (bind it to a key) |
| `:config-unset tabs.position` | back to `config.toml`'s value or the default |
| `:config-list-add`, `:config-dict-add` | add to a list or dict setting |
| `:config-diff` | everything that differs from the defaults (`ermine://configdiff`) |
| `:config-clear` | drop the `:set -t` changes; `--save` drops the saved ones too |

`ss` puts `:set ` on the command line; completion lists settings and their values.

## Per-site settings

Settings marked "Per-site" in [SETTINGS.md](reference/SETTINGS.md) can differ by URL. Each
`[[pattern]]` table has a `match` (a Chromium match pattern) and the settings:

```toml
[[pattern]]
match = "*://*.example.org/*"
"content.javascript.enabled" = false

[[pattern]]
match = "https://intranet.corp.example.com/*"
"content.images" = false
```

Patterns are `scheme://host/path` with `*` wildcards: `*://*.example.org/*` covers the
domain and its subdomains over any scheme.

`content.javascript.enabled`, `content.images` and `content.cookies.accept` change on the
next load of a matching page, as Chrome's site settings do: `:set -u '*://*.example.org/*'
content.javascript.enabled false` then `:reload` (`tsh` and `tsu` toggle it for the current
site). Settings a tab's browser is made with (`content.webgl`, `content.local_storage`,
`content.javascript.clipboard`, ...) apply to tabs opened after the change; `:set` says so.

### File pickers

`fileselect.handler = "external"` hands a page's file input to a command instead of the
system panel. The command writes the chosen paths, one per line, to the file `{}` stands
for, or prints them when there is no `{}`. On macOS, AppleScript's chooser can stand in
for the system panel:

```toml
"fileselect.handler" = "external"
"fileselect.single_file.command" = ["osascript", "-e", "POSIX path of (choose file)"]
```

`fileselect.multiple_files.command` takes any command that prints one path per line.
Folder uploads keep the system panel. In a download location prompt, `<Alt-e>`
(`:prompt-fileselect-external`) picks the folder with `fileselect.folder.command`.

### Keeping a site's tabs loaded

`tabs.discard.after` (minutes; see [the guide](GUIDE.md#memory)) takes patterns too.
`0` keeps a site's background tabs loaded, a smaller number frees a heavy site sooner:

```toml
[tabs.discard]
after = 30                   # background tabs unused this long are discarded; 0: never

[[pattern]]
match = "*://mail.example.com/*"
"tabs.discard.after" = 0     # never discarded

[[pattern]]
match = "*://*.youtube.com/*"
"tabs.discard.after" = 5
```

### The JavaScript JIT

`content.javascript.jit = false` runs a site's JavaScript in V8's interpreter only, as
Edge's enhanced security mode does: the JIT compilers, where most browser exploits start,
are not used. Ordinary pages work the same; compute-heavy scripts run many times slower
(a numeric loop: about 40 times), and WebAssembly is not available. Off everywhere:

```toml
"content.javascript.jit" = false
```

Off by default, on for the sites that need the speed:

```toml
"content.javascript.jit" = false

[[pattern]]
match = "*://teams.microsoft.com/*"
"content.javascript.jit" = true

[[pattern]]
match = "*://outlook.office.com/*"
"content.javascript.jit" = true

[[pattern]]
match = "*://*.github.com/*"
"content.javascript.jit" = true
```

Chromium decides it when a page gets its renderer process, so a change applies to pages
loaded after it; `:reload` applies it to an open page. It holds in private tabs too.

### Third-party cookies

`content.cookies.accept` is `no-3rdparty`: a page's own site keeps its cookies, the sites
it embeds (frames, scripts, images from elsewhere) get none, so an ad or analytics
network cannot recognise you from one site to the next. Brave and Safari do the same.
`all` lets every embedded site use its cookies, `never` refuses all cookies.

A sign-in that runs in a hidden frame of another site needs third-party cookies. Microsoft's
web apps are the common case: Teams, Outlook and SharePoint renew their sign-in in a frame
from `login.microsoftonline.com`, and without its cookies they ask you to sign in again or
loop. Allow third-party cookies on their pages only:

```toml
[[pattern]]
match = "*://teams.microsoft.com/*"
"content.cookies.accept" = "all"

[[pattern]]
match = "*://outlook.office.com/*"
"content.cookies.accept" = "all"

[[pattern]]
match = "*://*.sharepoint.com/*"
"content.cookies.accept" = "all"

[[pattern]]
match = "*://*.office.com/*"
"content.cookies.accept" = "all"
```

The pattern names the page in the tab (the top-level site), not the embedded one: on
`teams.microsoft.com` every frame keeps its cookies, while `login.microsoftonline.com`
framed by any other site still gets none. Paths in the pattern are ignored (Chromium's
cookie exceptions are per site), and the change applies at once. A pattern can only
loosen: with `content.cookies.accept = "all"` globally, a `no-3rdparty` pattern has no
effect. To go back to the old behaviour everywhere:

```toml
"content.cookies.accept" = "all"
```

### Tracking parameters

Links from ads, social sites and mail campaigns carry click ids (`?fbclid=...`,
`&gclid=...`, `msclkid`, `mc_eid`, ...) so the site you land on, and the network that
placed the link, can tell where you came from. `content.tracking_params` lists the
parameters Ermine takes out of a page's or frame's URL before the request goes out. The
default is Brave's list (its query filter's rule for every site, plus Instagram's
`igsh`/`igshid`): about 70 click and campaign ids that carry no page content. The request
is redirected to the URL without them; its other parameters keep their order and
encoding, and the fragment stays.

An entry ending in `*` names a prefix. The `utm_*` tags (`utm_source`, `utm_medium`, ...)
are left alone by default, since some sites read them, for example to show a landing page
for a campaign; to drop them too:

```toml
"content.tracking_params" = ["fbclid", "gclid", "msclkid", "utm_*"]
```

That replaces the list; `:config-list-add content.tracking_params utm_*` adds to the
default one instead. A site that needs one of the parameters (a mail service's
unsubscribe link, say) gets its own list, which replaces the global one on its pages:

```toml
[[pattern]]
match = "*://*.example-mail.com/*"
"content.tracking_params" = []
```

`ermine=debug` logs each one: `stripped fbclid from https://...`. Only top-level and frame
navigations are changed (a page's scripts and images keep their URLs), and only GET ones.

### HTTPS upgrade

`content.https_upgrade` (on) loads a page you ask for as `http://` (typed, a link, a
bookmark, a redirect) over `https://` first; this is Chromium's HTTPS-Upgrades, as in
Chrome. When the https attempt cannot connect, has a certificate or TLS error, gets no
answer within 3 seconds, or the server sends it back to `http://`, the `http://` page loads
and the host stays on http until Ermine restarts. There is no warning page in between.

Never upgraded: `localhost` and loopback addresses; names without a public suffix
(`printer.local`, `build.internal`, `nas.lan`, single-label intranet names such as
`http://wiki/`); private, link-local and shared (CGNAT, Tailscale) addresses; and URLs with
a port other than 80. Only the page in the tab is upgraded, not its frames. Off for a site
(the pattern names the host; paths are ignored), or everywhere:

```toml
[[pattern]]
match = "*://legacy.example.com/*"
"content.https_upgrade" = false

# "content.https_upgrade" = false
```

A pattern can only turn the upgrade off: with it off globally, a `true` pattern has no
effect.

### Fingerprinting

A site that cannot keep a cookie can still recognise a browser by what its scripts read:
the pixels a canvas or WebGL draws text and shapes with (they differ by GPU, driver and
fonts), the samples of a short audio render, the GPU's name, the number of cores, the
memory, the exact browser and system versions. Together these single out most browsers.
`content.fingerprinting` disguises them the way Brave does ("farbling"): the values a
page reads change a little, the same way for one site and differently for every other
site, so the site sees a stable browser and two sites cannot match their notes.

| | `standard` (default) | `strict` |
|---|---|---|
| Canvas: `toDataURL`, `toBlob`, `getImageData`, `OffscreenCanvas.convertToBlob` | the low bits of one pixel in every 32×16 block, taken from a copy: what is drawn on screen never changes | as standard |
| WebGL: `readPixels` | as the canvas | as the canvas |
| WebGL: unmasked vendor and renderer | the renderer without the GPU's model (`ANGLE (Apple, ANGLE Metal Renderer, Unspecified Version)`); the vendor, the graphics API and a software renderer's name stay | `Google Inc. (Google)` and `ANGLE (Google, Generic Renderer, Unspecified Version)` |
| Web Audio: an `AudioBuffer`'s samples, an `AnalyserNode`'s data | moved by less than 2^-15 (far below hearing) | as standard |
| `navigator.hardwareConcurrency` | between half the cores (at least 2) and all of them | as standard |
| `navigator.deviceMemory` | 4 or 8 on a machine with 8 GB or more | as standard |
| `navigator.userAgentData.getHighEntropyValues` | versions without their minor numbers (`156.0.0.0`, `15.0.0`) | also no architecture and bitness |
| `screen` | as it is | the window's size, at the screen's corner, 24-bit colour |
| `navigator.getBattery` | as it is | not there |
| `navigator.mediaDevices.enumerateDevices` | as it is | before a permission, one device per kind |

The noise is keyed on the site (the registrable domain: `mail.example.com` and
`www.example.com` are one site) of the page in the tab, and its frames follow the page: an
embedded frame from another site reads what the page would. The key is new at every
start, and every private tab has its own, so a site cannot link your visits across
runs or into a private tab by these values. Repeated reads agree, and reading a
canvas in pieces gives what reading it whole gives.

Per site, or off:

```toml
# "content.fingerprinting" = "strict"      # everywhere

[[pattern]]
match = "*://*.example.com/*"              # a site that misbehaves
"content.fingerprinting" = "off"
```

Patterns are matched against the page in the tab, on scheme, host and port (a frame
knows its page's origin, not its path). A change applies to pages loaded after it;
`ermine://security` lists each open page's level and whether its document got it.

What it does not cover: scripts in workers (a worker's `navigator.hardwareConcurrency`
and `OffscreenCanvas` are the real ones), WebGL's other parameters (limits, extensions,
shader precision), WebGPU, the fonts installed (measured through text widths), CSS media
queries (`device-width`, colour depth) and the HTTP client hints a site asks for with
`Accept-CH`. A site with a canvas-based check that compares exact pixel values (rare)
can fail at `standard`: turn it off for that site. The script runs before the page's own
in every document, adds no process or thread, and costs about 0.2 ms per document (0.6 ms
where V8 compiles it afresh).

## Phishing and malware warnings

Ermine stops four kinds of trap with a warning page, `ermine://warning`, which says what
it found and why: the address, the list that names it or the site it imitates. All of it
is checked on your computer; nothing about the pages you visit is sent anywhere (only the
block lists are downloaded). One switch per check:

| Setting | Default | Stops |
|---|---|---|
| `content.safety.lists` | malware-filter's phishing and URLhaus lists | sites on a list of known phishing and malware sites |
| `content.safety.lookalike` | `true` | domains that imitate another (`rnicrosoft.com`, `pаypal.com`) |
| `content.safety.signin` | `true` | pages dressed as Microsoft's sign-in on a host that is not Microsoft's |
| `content.safety.clipboard` | `true` | pages that copy a command and ask you to run it ("ClickFix") |

The warning page has three buttons. **Go back** returns to the page before (or closes the
tab when there is none). **Continue once** loads the page and lets that host through for
that check until Ermine quits. **Always allow this site** adds the host to
`content.safety.allow` in `autoconfig.toml` (as `:config-list-add` does) and loads the
page; a host there is never stopped by any of the four. `ermine://security` lists every
warning of the run with what you chose, and the lists' sizes and age; the
`security.warning` RPC event reports each warning to scripts.

### Block lists

A page whose host (or a parent domain of it) or URL is on a list is stopped before
anything is sent to it; redirects to one too. Frames, scripts and images from a listed
host are cancelled without a warning. The defaults are malware-filter's [phishing
list](https://gitlab.com/malware-filter/phishing-filter) (OpenPhish and PhishTank) and its
list of the [URLhaus](https://urlhaus.abuse.ch/) malware URLs that are online, both
updated twice a day. Lists in adblock syntax (`||host^`, `||host/path^`), hosts files
(`0.0.0.0 host`) and plain host or URL lists are read; wildcard and exception rules are
skipped. Remote lists must be https; a local file is `file:///path`.

The lists are downloaded with the ad block lists by `:adblock-update`, and by Ermine
itself once the first page of a start has loaded when they are more than a day old (or
when `content.safety.lists` changes). They are kept in `safety-lists.dat` in the home
directory, about 160,000 entries in 1.3 MiB of memory (8 bytes an entry, whatever its
length). `[]` turns the check off:

```toml
"content.safety.lists" = []
```

Microsoft's sign-in hosts and `content.safety.signin_hosts` are never stopped by a list,
whatever it says.

### Look-alike domains

Before a page loads, its registrable domain (`example.co.uk` for `mail.example.co.uk`) is
compared with about 150 domains phishing imitates most (Microsoft, Google, Apple, Amazon,
PayPal, GitHub, banks, Okta, DocuSign, Dropbox, the social networks), with the sites you
visited five times or more, and with `content.retention.keep`. It is a look-alike when:

- its letters pass for the other's: `rnicrosoft.com` (`rn` for `m`), `g00gle.com`,
  `pаypal.com` with a Cyrillic `а`, accented letters;
- its name mixes alphabets as no real name does (Latin with Cyrillic or Greek; Latin with
  Chinese, Japanese or Korean is fine);
- it is one letter away from a name of six letters or more: one inserted, left out,
  replaced or two swapped (`micosoft.com`, `pay-pal.com`). Everyday words among the names
  (`office`, `target`) are compared by their letters only, since real sites sit one
  letter from them.

Never warned about: a domain you have visited before (any page of it in the history), the
domain itself, its name under another ending (`google.de`, `github.io`) and hosts in
`content.safety.allow`. Takes URL patterns, matched against the URL loaded.

### Fake Microsoft sign-in pages

A page that looks like Microsoft's sign-in but is not on Microsoft's hosts is where a
corporate password is most often stolen. In a page with a password or e-mail field Ermine
looks, after it loads and when such a field gets the focus, for Microsoft's sign-in form
(its field names and ids), files from Microsoft's sign-in servers
(`aadcdn.msftauth.net` and the like), Microsoft's banner logo and the "Sign in to your
account" title. Two of these, one of them the form or the files, on a host that is not
Microsoft's, and the tab goes to the warning page before you type.

Never warned about: Microsoft's sign-in hosts (`login.microsoftonline.com`,
`login.microsoft.com`, `login.live.com`, `login.windows.net`, `account.microsoft.com`,
`*.microsoftonline.com`, `*.microsoftonline.us`, `*.b2clogin.com`, `*.ciamlogin.com`,
`auth.entra.authorities`), Microsoft's own domains (`office.com`, `sharepoint.com`, ...),
Okta and ADFS pages (`/adfs/` paths), and `content.safety.signin_hosts`, which is where
your organisation's own sign-in hosts go: a custom domain of Entra External ID or Azure
AD B2C, an ADFS or Okta host on a company domain. Each entry covers its subdomains:

```toml
"content.safety.signin_hosts" = ["login.contoso.com", "sts.contoso.com"]
```

A "Sign in with Microsoft" button on another site (Microsoft's logo next to the site's
own form) is one sign, so it is not warned about. Takes URL patterns, matched against the
page in the tab. A copy of the sign-in in a frame of another site is warned about too: the
warning names the frame's host, which Continue once and Always allow apply to, and the
page under "In a frame of".

### Paste-this-command traps

"ClickFix" pages show a fake check ("Verify you are human: press Win+R, Ctrl+V, Enter")
after copying a command that installs malware. Ermine lets a page write the clipboard
only while you interact with it (a click or a key just before, Chromium's user
activation); a write at any other time is refused. A write whose text is a command for
the Run box or a terminal (PowerShell, `mshta`, `cmd /c`, `rundll32`, `regsvr32`,
`osascript`, `Invoke-WebRequest`, `iex`, a download or a base64 text piped into a
shell, `bash -c`, a command ending in an "I am not a robot" comment) is taken back off
the clipboard and the tab goes to the warning page. A URL, a code snippet or an install
line without those (`npm install`, `git clone ...`) copies as usual. So does a command
the page shows: a copy button next to `curl ... | sh` on rustup.rs, brew.sh or a README
copies what you can read, while a ClickFix page copies a command it does not show. A
shown command is still stopped when it ends in an "I am not a robot" comment. Takes URL
patterns, matched against the page in the tab. A frame of another site is guarded the same
way, and its warning names the frame's host.

### Allowing a site

`content.safety.allow` lists hosts none of the four checks stops; each entry covers its
subdomains. "Always allow this site" adds the host shown; to remove one:

```
:config-list-remove content.safety.allow www.example.com
```

The checks are cheap: a navigation is checked in a few microseconds, the page scripts
run once per page with a sign-in field and once per copy, and the default lists take
about 1.3 MiB.

## Saved passwords

After a sign-in Ermine asks whether to save the login in the system's secret store (the
macOS Keychain, the Linux Secret Service); `<Ctrl-Shift-L>` (`:password-fill`) fills it
later, `ermine://passwords` lists and deletes ([GUIDE.md](GUIDE.md#passwords),
[SECURITY.md](SECURITY.md#saved-passwords)). `passwords.save` decides whether Ermine asks:

```toml
"passwords.save" = false              # never ask (:password-save still saves)

[[pattern]]                           # or keep it on, but not for one site
match = "*://*.example.com/*"
"passwords.save" = false
```

`N` at the prompt (or `:password-never`) puts a site on the never list instead,
`:password-never -r` takes it off. Filling needs no setting: it happens only on the key,
in a frame of the login's exact origin. Another key: `[bindings.insert]
"<Ctrl-Shift-k>" = "password-fill"` (and the same under `[bindings.normal]`).

## Forgetting sites

Ermine keeps every site's cookies, storage and history until you clear them, as other
browsers do. `content.retention.forget_after` turns that around: a site is forgotten that
many minutes after its last page closed, unless `content.retention.keep` lists it. Brave's
"forget me when I close this site" forgets the sites you mark; this forgets every site
except the ones you mark.

```toml
[content.retention]
forget_after = 30                          # minutes; 0 (the default) forgets nothing
keep = ["github.com", "mail.example.com"]  # each domain with all its subdomains
```

What "forgotten" covers, per site (a registrable domain: `mail.example.com` and
`www.example.com` are both `example.com`):

- its cookies;
- its site storage: local storage, IndexedDB, Cache Storage, service workers, file
  systems, shared storage and storage buckets, also what its frames stored under other
  sites this run (Chromium keeps a frame's storage apart per top-level site);
- its rows in the history, so completion, `ermine://history` and the start page's tiles
  stop showing it.

The HTTP cache is shared by all sites and stays (`:history-clear` does not empty it
either). Private tabs are not affected: they keep nothing past the tab anyway.

When:

- a site counts as open while a tab or pane that is not private shows one of its
  pages (a discarded tab counts); its clock starts when the last one closes or navigates
  away, and opening it again stops the clock;
- cookies of sites you never opened as a page (the trackers in other sites' frames) go
  once they have not been read for `forget_after` minutes, checked whenever a site is
  forgotten and at startup;
- at startup, every site not kept and not in the restored session whose last visit is
  older than `forget_after` is forgotten at once. **Turning the setting on does the same**:
  the history of every site you have not visited in the last 30 minutes goes, unless the
  keep list names it. Fill in the keep list first.

Ermine schedules each wipe for the moment the next site is due; it does not poll. Each
forgotten site is one line in the log (`ermine://log`):
`retention: forgot example.com (cookies 4, storage, history 12)`. `ermine://retention`
lists the keep list, the open sites, the sites waiting with the time left, and the last
sites forgotten. `:retention-forget example.com` forgets a site now (even while it is
open); `:retention-forget` forgets every site that is neither kept nor open.

A recipe for work: keep the sites whose sign-in should last, and the single sign-on
hosts, or every wipe signs you out and the next page asks for your password (and MFA)
again. For Microsoft Entra ID (Office 365, Teams, Azure):

```toml
[content.retention]
forget_after = 30
keep = [
    "microsoftonline.com",   # login.microsoftonline.com: the sign-in itself
    "microsoft.com",         # login.microsoft.com, account.microsoft.com
    "office.com",            # outlook.office.com, www.office.com
    "sharepoint.com",        # OneDrive and SharePoint (example-my.sharepoint.com)
    "example.com",           # the company's own domains
    "okta.com",              # the identity provider, if it is not Microsoft's
]
```

For Google: `keep = ["google.com", "youtube.com"]` (Gmail, Drive and the account itself
are all `google.com`). Without `forget_after` none of this is needed: Ermine forgets
nothing by itself, and the keep list does nothing.

`auth.cookies.persist_session` is a separate list: it decides which sign-in cookies
without an expiry survive a start that does not restore your tabs ([SSO.md](SSO.md#staying-signed-in)).
A host it names but the keep list does not is still forgotten after `forget_after`.

Keep entries match on dot boundaries: `example.com` keeps `example.com`, `www.example.com`
and `a.b.example.com`, not `notexample.com`; `.example.com` and `*.example.com` mean the
same. A kept host inside a forgotten site stays: with `keep = ["gist.github.com"]`,
forgetting `github.com` spares the cookies, storage and history of `gist.github.com` (but
the `.github.com` cookies, which sign you in to both, go).

## Key bindings

```toml
[bindings.normal]
",t" = "tab-next"
"<Ctrl-y>" = "yank"
"d" = "null"                       # remove a default binding
",m" = "spawn mpv {url}"

[bindings.insert]
"<Ctrl-e>" = "edit-text"

[bindings.key_mappings]
"<Ctrl-[>" = "<Escape>"            # this key acts as that one, in every mode
```

Modes: `normal`, `insert`, `command`, `hint`, `caret`, `passthrough`, `prompt`, `yesno`,
`set_mark`, `jump_mark`, `record_macro`, `run_macro`. Your bindings win over the defaults
([KEYS.md](reference/KEYS.md)). At runtime, `:bind ,x open example.org` and `:unbind ,x`
change the bindings and save them to `autoconfig.toml`; `:bind --mode insert KEY CMD` for
another mode; `:bind -d KEY` restores a default.

### Key syntax

| Write | Means |
|---|---|
| `x`, `X`, `;` | that character (`X` is Shift+x) |
| `gg`, `<Meta-p>n` | a sequence: one key after the other |
| `<Ctrl-x>`, `<Alt-x>`, `<Shift-x>` | chords; modifiers combine: `<Ctrl-Shift-t>` |
| `<Meta-x>` | ⌘x on macOS, the Super key on Linux; `<Cmd-x>` and `<Super-x>` are the same |
| `<Return>`, `<Escape>`, `<Tab>`, `<Space>`, `<Backspace>`, `<Up>`, `<PgDown>`, `<F1>` | named keys |

Upper and lower case are the same key inside `<...>`: `<Meta-P>` is ⌘p. Write
`<Meta-Shift-p>` for ⌘⇧p. Linux has no ⌘ for applications, so Ermine binds its ⌘ chords
twice, as `<Meta-...>` and `<Alt-...>`; bind your own the same way if you use both systems.

## Aliases

```toml
[aliases]
q = "close"
qa = "quit"
w = "session-save"
wq = "quit --save"
wqa = "quit --save"
gh = "open -t https://github.com/"
```

`:gh` now opens GitHub in a new tab. The first five lines are the defaults; keep them.

## Startup scripts

```toml
startup = ["python3 ~/.ermine/scripts/tabsearch.py", "node ~/.ermine/scripts/hello.js"]
```

A bare program name is looked up on Ermine's own `$PATH`, which is minimal when Ermine is
started from the Dock, so give the full path (`~` and `~/` are expanded).

`ermine-extras` (`:jump`, `:pr`, `:term`) ships in the bundle. Its commands and keys are
there from the start, but the process starts only at the first use of one of them and
exits after 10 minutes without one; `extras.enabled = false` turns it off. A `startup`
entry that runs an `ermine-extras` of your own (`"~/.cargo/bin/ermine-extras"`, built
from `extras/`) takes its place and runs as long as Ermine.

Each entry is a command line run once the first tab exists, with `ERMINE_RPC_SOCKET` and
`ERMINE_DIR` set, typically an RPC script that adds commands ([RPC.md](RPC.md)). Commands
and bindings a script adds go away when it exits.

### Plugins

Besides `ermine-extras`, the bundle ships four plugins, off until a `startup` line names
them. The starter `config.toml` lists each one commented out, with this installation's
path; a `config.toml` that predates them got the same section once, at the first start of
1.14.1 or later (not when it already had a `startup` key or an `extras.enabled` line),
and `config.example.toml` always has it:

| Plugin | Adds | Needs |
|---|---|---|
| `python3 PLUGINS/python/tab_search.py` | `:tab-search [TEXT]` (`,/`): focus the first tab or pane whose title or URL has the text; `:tab-dedupe`: close panes that repeat a URL | `python3` |
| `python3 PLUGINS/python/pass_fill.py` | `:pass [-u]`: fill the login form from `pass` (`-u` the username only) | `python3`, `pass` |
| `node PLUGINS/node/reader.js` | `:reader [-p]` (`,r`): the page's text in a clean tab (`-p` a pane); `:summarize`: a summary by Claude | `node`; `ANTHROPIC_API_KEY` for `:summarize` |
| `BIN/ermine-example-tabs` | `:tab-sort`: sort the window's tabs by URL; `:tab-count`: tabs per host | nothing |

`PLUGINS` is `/Applications/Ermine.app/Contents/Resources/plugins` on macOS and
`~/.local/lib/ermine/plugins` on Linux; `BIN` is `/Applications/Ermine.app/Contents/MacOS`
and `~/.local/lib/ermine`. The scripts find the SDKs they import next to them
(`PLUGINS/sdks/`). On macOS, `python3` without Homebrew's or the Xcode command line tools
is a stub that offers to install the tools, so none of the plugins runs by default.

```toml
startup = [
  "python3 /Applications/Ermine.app/Contents/Resources/plugins/python/tab_search.py",
]
```

A plugin's keys are bound only where nothing binds them already, as `ermine-extras` does.
Their sources are under `examples/` in the repository, a starting point for your own.

## Search engines

```toml
[url.searchengines]
DEFAULT = "https://duckduckgo.com/?q={}"
gh = "https://github.com/search?q={}"
w = "https://en.wikipedia.org/w/index.php?search={}"
```

`{}` is replaced by the search terms. `:open rust lifetimes` searches with `DEFAULT`,
`:open gh ermine` with `gh`. `url.auto_search` decides when input counts as a search:
`naive` (default) and `schemeless` search unless the input looks like a URL, `never` treats
everything as a URL.

## Start page

```toml
[url]
start_pages = ["ermine://start"]       # opened at startup
default_page = "ermine://start"        # new tabs without a URL (`ga`, `<Meta-t>n`)
```

`ermine://start` is a search box using the `DEFAULT` engine, a "Getting around" row with
the keys for back, forward, find, copy, bookmarks and help (read from your bindings, so a
rebinding shows there), and tiles for your quickmarks, top-level bookmarks and most
visited sites. With `auto_save.session = true` the last session comes back instead of the
start pages.

## Themes

```toml
"colors.theme" = "gruvbox-dark"
```

A theme colours the tab bar, the status bar, the completion menu, the key hint row,
prompts, messages, the hint labels, the borders between a tab's panes and the `ermine://`
pages. The themes:

| `colors.theme` | Look |
|---|---|
| `ermine` | Ermine's own dark look (the default; the colours Ermine always had) |
| `light` | a light look in GitHub's colours |
| `catppuccin-mocha` | Catppuccin's darkest flavour |
| `catppuccin-latte` | Catppuccin's light flavour |
| `gruvbox-dark` | Gruvbox, dark with the hard background |
| `gruvbox-light` | Gruvbox, light |
| `nord` | Nord's polar night and frost |
| `tokyo-night` | Tokyo Night, the night style |

`ermine://themes` (the `themes` link at the top of every `ermine://` page) shows each one
with a strip of its colours: click one to use it. That and `:set colors.theme NAME`
(`<Tab>` completes the names) apply at once, also to the `ermine://` pages already open
(without reloading them), and save the choice in `autoconfig.toml`.
Web pages keep their own colours; `colors.webpage.preferred_color_scheme` tells them
which scheme you prefer.

### Overriding one colour

Every colour a theme paints is one of qutebrowser's `colors.*` settings, and a value you
set yourself, in `config.toml`, `autoconfig.toml` or with `:set`, wins over the theme's:

```toml
"colors.theme" = "nord"

[colors.statusbar.insert]
bg = "#3b4f3b"             # the whole bar turns green in insert mode, as in qutebrowser
fg = "white"               # and the mode's label is white
```

What each setting colours in Ermine:

| Settings | Colour |
|---|---|
| `colors.tabs.bar.bg` | the tab bar |
| `colors.tabs.{odd,even}.{fg,bg}`, `.selected.*`, `.pinned.*`, `.pinned.selected.*` | a tab's title and background (odd and even count from tab 1) |
| `colors.statusbar.<mode>.bg` | the status bar in that mode: `normal`, `insert`, `passthrough`, `caret`, `caret.selection`, `command`, `private` (a private tab), `command.private` |
| `colors.statusbar.<mode>.fg` | the mode's label (`-- INSERT MODE --`); `command.fg` the typed text, `private.fg` the `[private]` mark, `normal.fg` the tab counter and pending keys |
| `colors.statusbar.url.fg`, `url.success.https.fg`, `url.success.http.fg` | the URL while loading, and once loaded over https or anything else |
| `colors.completion.fg` | the three columns: one colour, or a list of three |
| `colors.completion.{odd,even}.bg` | the rows (even also fills the menu) |
| `colors.completion.category.{fg,bg,border.top,border.bottom}` | category headers; `category.fg` also labels the modes with no colours of their own (hint, register, ...) and the key hint's title (`x window/view:`); with `category.bg` it is the `:keys` topic strip |
| `colors.completion.item.selected.{fg,bg,border.top,border.bottom}` | the selected row (`fg` is its first column) |
| `colors.prompts.fg`, `.bg`, `.selected.{fg,bg}` | a question in the status bar, the bar while it asks, the selected choice |
| `colors.messages.{error,warning,info}.{fg,bg,border}` | a status bar message (a background and border only when not `transparent`) |
| `colors.keyhint.{fg,suffix.fg,bg}` | the key hint row: words (and, dimmed, the page marker and help key), keys and `+groups`, background |
| `colors.hints.{fg,bg,match.fg}` | the hint labels |

Colours are `#rgb`, `#rrggbb`, `#aarrggbb` (Qt's order), `rgb(r, g, b)`, `rgba(r, g, b, a)`,
an SVG name (`darkgreen`) or `transparent`. The status bar and menus draw the first stop
of a `qlineargradient(...)`; the hint labels draw the gradient. A value the chrome cannot
draw (`hsv(...)`) leaves the theme's colour. The other `colors.*` settings (the tab load
indicator, the progress bar, the completion scrollbar and match colours, URL colours for
hovered links, errors and warnings, the prompt border, tooltips, context menus) colour
nothing Ermine draws; `ermine --check-config` names them. A light status bar turns the
chrome's own strokes (separators, the text cursor) light too.

## PDF files

PDFs always open in the tab, in Chromium's built-in viewer, as in Chrome; Ermine ships no
pdf.js. `content.pdfjs` is accepted for qutebrowser configs but has no effect (in
qutebrowser it switches pdf.js on; with it off, QtWebEngine uses the same Chromium viewer
Ermine always uses). `:prompt-open-download --pdfjs` (`<Ctrl-p>` in the download prompt)
shows the downloaded file in a new tab. A PDF sent as an attachment
(`Content-Disposition: attachment`) downloads.

## Chromium updates

Ermine can tell you when Chrome has a security release that Ermine's Chromium lacks. It is
off by default (since 2.0.0: a request to Google is something you opt into), and Ermine's
own releases follow Chromium's anyway. With

```toml
[chromium.update_check]
enabled = true
```

once a day, ten seconds after the first page has loaded, Ermine asks Google's version
history API (`versionhistory.googleapis.com`) for the Chrome stable releases on your
platform that are newer than the Chromium it runs on; the request and the answer are each
under a kilobyte. When Chrome has a security update of the same major (`Chromium security
update: 156.0.8078.80 is out, Ermine runs 156.0.8078.48`) or a newer major (`Chromium 157
is out`), the statusbar says so, at most once a day, and `ermine://version` shows the latest
stable release, when it was checked, and that Ermine is behind: time to update Ermine, or to
ask for a release with the new Chromium. The last answer is kept in
`cache/chromium-check.json`, so a restart does not ask again. Being offline shows nothing.

## Common settings

```toml
[tabs]
position = "bottom"          # top or bottom; left and right are refused
show = "multiple"            # always, never, multiple, switching
last_close = "close"         # closing the last tab closes the window
background = true            # tabs opened by middle-click stay in the background
discard.after = 30           # minutes before a background tab gives its memory back; 0: never

[auto_save]
session = true               # restore the open tabs at the next start

[downloads.location]
directory = "~/Downloads"
prompt = false               # save without asking

[editor]
command = ["kitty", "nvim", "{file}"]

[hints]
chars = "arstdhneio"         # labels from these keys
mode = "letter"              # letter, number, word

[content.blocking]
method = "both"              # auto, adblock, hosts, both
whitelist = ["*://*.example.org/*"]

[colors.webpage]
preferred_color_scheme = "dark"    # what pages see: auto (follow the desktop), light, dark

[zoom]
default = "110%"

[keyhint]
delay = 300                  # ms before the key hint row; blacklist = ["*"] turns it off

[panes]
layout = "tile"              # new tabs: tile or monocle
ratio = 0.6                  # master column share of the width
new_position = "stack"       # stack or master

[input.insert_mode]
auto_load = true             # enter insert mode when a page focuses a field on load
```

## Memory and speed

Most of Ermine's memory is Chromium's, and most of that is renderer processes. Since
1.7.0 the tabs of one site share one (`process-per-site`); qutebrowser gives every tab its
own (`process-per-site-instance`). Two settings decide this. Both are Chromium switches,
read once before Chromium starts, so they take effect at the next start (`:restart`), not
with `:set`.

```toml
[qt.chromium]
process_model = "process-per-site-instance"  # a renderer per tab (the default is per site)
low_end_device_mode = "always"               # smaller renderers, no spare one; auto, always, never
```

What they did for 10 tabs of two local sites (all of Ermine's and Chromium's processes,
`tools/perf.py --only models`; macOS footprint, Linux PSS):

| | renderers (macOS) | macOS | Linux |
|---|---|---|---|
| `process_model = "process-per-site-instance"` | 12 | 619 MiB | 634 MiB |
| default (`process-per-site`) | 3 | 366 MiB | 567 MiB |
| `low_end_device_mode = "always"` | 11 | 586 MiB | 629 MiB |
| both | 2 | 330 MiB | 560 MiB |

`process-per-site` saves the most when many tabs show the same sites (a wiki, a ticket
tracker, mail); tabs of one site then share a process, so a busy page can briefly slow
its siblings while both work, and a crash reloads them together. Two busy panes of one
web app side by side are the case for `process-per-site-instance`. Site isolation stays on: a renderer
still holds pages of one site only, and a cross-site frame still gets a process of its
own. `low_end_device_mode = "always"` is Chromium's mode for small machines: it drops
the spare renderer Chromium keeps ready for the next tab (new tabs start a little
slower) and runs pages with less memory and less caching. `single-process` is refused
with a warning: CEF does not support it, and it would run every site inside the browser.

`scrolling.smooth` (on by default since 3.1.0; qutebrowser's default is off) decides
whether Chromium animates the scrolling it does itself (arrow keys, Space, the mouse
wheel), as Chrome does; off, each press jumps 40 px in one frame, which reads as choppy
when a key is held. Ermine's own scroll commands (`j`, `k`, `<Ctrl-d>`,
`gg`, `G`) always jump. It is a start-up switch too.

## Checking your config

`ermine --check-config` reads `config.toml` and `autoconfig.toml` as a start would and
prints parse errors, names removed in 1.0.0 (with what to write instead), unknown settings,
refused values and bindings to commands that do not exist. It exits 0 when it finds
nothing, 1 otherwise. Run it after upgrading.
