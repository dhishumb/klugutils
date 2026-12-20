#!/usr/bin/env python3
"""Generate crates/ermine-core/src/settings.rs from qutebrowser's configdata.yml.

    uv run --no-project --with pyyaml python -I tools/gen-settings.py path/to/configdata.yml

Dev tool only (like tools/testserver); the browser itself is Rust. Emits the setting table
(name, type, element type, valid values, bounds, pattern support, description) and a
`default_value()` function with every default as a `Value` literal. `bindings.default` is
skipped: the bindings live in defaults.rs.
"""
import subprocess, sys, yaml

SKIP = {"bindings.default"}
# Defaults that Ermine changes on purpose: the home screen is the shortcuts page, tabs
# of one site share a renderer (fewer processes, threads and memory; 1.7.0), and the sites
# a page embeds get no cookies (Brave's and Safari's default). Chromium's own scrolling
# (arrow keys, Space, the wheel) glides as in Chrome instead of jumping 40 px (3.1.0).
OVERRIDES = {
    "scrolling.smooth": True,
    "url.default_page": "ermine://start",
    "url.start_pages": ["ermine://start"],
    "qt.chromium.process_model": "process-per-site",
    "content.cookies.accept": "no-3rdparty",
}
# Descriptions say "Ermine" where qutebrowser's say "qutebrowser" for the running app
# (`desc_for`). These are rewritten first, where the plain replacement would be wrong:
# (setting, text in qutebrowser's description, Ermine's text). A missing text fails the run,
# so an upstream rewording is noticed.
DESC_FIXES = [
    ("qt.chromium.process_model", None,
     "Which Chromium process model to use, read at start. `process-per-site` (Ermine's default): the tabs of one site share a renderer process, so fewer processes, threads and memory; a crash or a busy page there affects that site's other tabs. `process-per-site-instance`: a renderer per tab, the default before 1.7.0. Site isolation stays on in both: a renderer only ever holds pages of one site. `single-process` is refused (CEF does not support it)."),
    ("backend", None,
     "Backend to use to display websites. Accepted so qutebrowser configs load; Ermine always renders with Chromium (CEF) and ignores it."),
    ("content.cookies.accept", None,
     "Which cookies to accept. `no-3rdparty` (Ermine's default): a page's own site sets and reads cookies, the sites it embeds (frames, scripts, images from elsewhere) get none, which is how a tracker follows you across sites (Chromium's third-party cookie blocking); `no-unknown-3rdparty` is the same. `all`: the embedded sites get theirs too. `never`: no cookies at all. Takes URL patterns, matched against the page in the tab (the top-level site): `all` for a site lets the sites its pages embed use their cookies there, which sign-ins that run in a frame need (Microsoft Teams, Outlook and SharePoint: docs/CONFIG.md, \"Third-party cookies\"); `never` for a site refuses its own cookies. A pattern cannot block third-party cookies on one site while the global value is `all`. Applies to pages loaded after a change."),
    ("spellcheck.languages",
     ". You can check for available languages and install dictionaries using scripts/dictcli.py. Run the script with -h/--help for instructions.",
     ", as Chromium's dictionaries. Empty: the languages of `content.headers.accept_language` that name a region (`en-US`), else the locale's. macOS checks with the system spell checker, which detects the language itself; Linux uses a Hunspell dictionary per language, which Chromium downloads into the profile."),
    ("completion.timestamp_format",
     ", qutebrowser uses both sqlite and Python to format its timestamps.",
     "."),
    # The one-day rule (`ermine_core::aging`): nothing in memory grows without end.
    ("completion.cmd_history_max_items",
     "0: no history / -1: unlimited",
     "0: no history / -1: up to 5000."),
    ("downloads.remove_finished",
     "If set to -1, downloads are never removed.",
     "If set to -1, a finished download stays in the list for a day; the list keeps at most 200 finished ones whatever the value."),
    ("tabs.undo_stack_size",
     "(-1 for no maximum).",
     "(-1: up to 1000). A closed tab not restored within a day is forgotten."),
]

def desc_for(name, desc):
    for fname, old, new in DESC_FIXES:
        if fname != name:
            continue
        if old is None:
            return new
        if old not in desc:
            sys.exit(f"DESC_FIXES: {name}: text not found: {old!r}")
        desc = desc.replace(old, new)
    # `descriptions_say_ermine` in crates/ermine-core/src/commands.rs checks the result.
    return desc.replace("qutebrowser", "Ermine")

# Ermine-only settings (the `auth.*` and `panes.*` namespaces, which qutebrowser does not
# have, `content.javascript.jit`, `content.viewer.*`, `content.tracking_params`,
# `content.fingerprinting`,
# `content.https_upgrade`, `tabs.discard.*`, `extras.enabled`,
# `chromium.components.enabled`, `chromium.update_check.enabled`, `content.retention.*`,
# `window.fullscreen`,
# `colors.theme`, `content.safety.*` and `passwords.save`); same shape as configdata.yml
# entries.
EXTRA = {
    "auth.kerberos.server_allowlist": {
        "type": {"name": "List", "valtype": "String"}, "default": [], "restart": True,
        "desc": "Servers Kerberos/NTLM (Negotiate) may authenticate to, as Chromium's --auth-server-allowlist: hostnames or wildcards such as `*.corp.example.com`, no scheme. Empty: no integrated authentication. Needs a restart.",
    },
    "auth.kerberos.delegate_allowlist": {
        "type": {"name": "List", "valtype": "String"}, "default": [], "restart": True,
        "desc": "Servers Kerberos may delegate (forward) the user's credentials to (Chromium's --auth-negotiate-delegate-allowlist). Same syntax as `auth.kerberos.server_allowlist`. Needs a restart.",
    },
    "panes.layout": {
        "type": {"name": "String", "valid_values": ["tile", "monocle"]}, "default": "tile",
        "desc": 'How a new tab shows its panes: `tile` (dwm: a master column on the left, the other panes stacked on the right) or `monocle` (the focused pane alone; the others stay open, hidden). `pane-zoom` and `pane-layout` change it per tab.',
    },
    "panes.ratio": {
        "type": {"name": "Float", "minval": 0.1, "maxval": 0.9}, "default": 0.55,
        "desc": "The master column's share of a new tab's width (dwm's mfact). `pane-ratio` changes it per tab.",
    },
    "panes.masters": {
        "type": {"name": "Int", "minval": 1, "maxval": 8}, "default": 1,
        "desc": "How many panes share the master column of a new tab (dwm's nmaster). `pane-masters` changes it per tab.",
    },
    "panes.new_position": {
        "type": {"name": "String", "valid_values": ["stack", "master"]}, "default": "stack",
        "desc": "Where `pane-new` puts a pane: `stack` (the bottom of the stack, so the panes on screen keep their places; plyterm's default) or `master` (the master column, dwm's way).",
    },
    "panes.borders": {
        "type": "Bool", "default": True,
        "desc": "Draw a border around each pane of a tab, with the focused pane's highlighted. `false` lays panes edge to edge with no gaps.",
    },
    "auth.entra.enabled": {
        "type": "Bool", "default": True,
        "desc": "Ask the macOS Enterprise SSO extension (Company Portal, installed by MDM) for the device's Entra ID sign-in cookies when navigating to an Entra authority and attach them to the request, so the sign-in counts as this managed device. `ermine://sso` shows what the extension answered. No effect where no extension is registered.",
    },
    "auth.entra.authorities": {
        "type": {"name": "List", "valtype": "String"},
        "default": ["login.microsoftonline.com", "login.microsoft.com", "sts.windows.net", "login.partner.microsoftonline.cn", "login.microsoftonline.de", "login.microsoftonline.us"],
        "desc": "Entra ID authority hosts the device sign-in applies to (Firefox's list: the public cloud, sovereign clouds).",
    },
    "auth.cookies.persist_session": {
        "type": {"name": "List", "valtype": "UrlPattern"}, "default": [],
        "desc": 'URL patterns whose session cookies (cookies without an expiry) are kept across every restart, e.g. `["*://*.okta.com/*", "*://login.microsoftonline.com/*", "*://jira.example.com/*"]`. Without an entry Ermine treats session cookies as Chrome does: they come back when a start restores the last session (after a crash, `:restart`, an upgrade, or every start with `auto_save.session`) and are deleted at any other start. Persistent cookies, which carry most sign-ins (Google\'s among them), are always kept and need no entry. Empty: no site is kept beyond that.',
    },
    "auth.netrc.enabled": {
        "type": "Bool", "default": True,
        "desc": 'Answer HTTP and proxy authentication challenges from the netrc file (`content.netrc_file`, else `~/.netrc`) before asking.',
    },
    "auth.client_cert.select": {
        "type": {"name": "String", "valid_values": ["ask", "auto", "never"]}, "default": "ask",
        "desc": 'What to do when a server asks for a client certificate and no `auth.client_cert.rules` entry decides: `ask` (a single matching identity is used without asking), `auto` (the first identity Chromium offers), `never` (continue without a certificate).',
    },
    "auth.client_cert.rules": {
        "type": {"name": "List", "valtype": "Dict"}, "default": [],
        "desc": 'Client certificate rules: a list of tables with `pattern` (a URL pattern the server must match), and optionally `subject` and `issuer` (text the identity\'s subject / issuer name must contain). The first rule whose pattern matches picks the first offered identity satisfying it. Example: `[{pattern = "https://*.corp.example.com/*", issuer = "Corp CA"}]`.',
    },
    "content.javascript.jit": {
        "type": "Bool", "default": True, "supports_pattern": True,
        "desc": "Compile JavaScript with V8's JIT compilers. `false` runs a site's scripts in V8's interpreter only (Chromium's per-site JIT setting, the renderer gets `--jitless`): compute-heavy scripts run many times slower and WebAssembly is unavailable, but the compilers behind most browser exploits are out of reach. Takes URL patterns, so the JIT can be off by default and on for chosen sites. A change applies to pages loaded after it (`:reload` applies it to an open page).",
    },
    "content.tracking_params": {
        "type": {"name": "List", "valtype": "String"},
        # Brave's query filter (brave-core components/query_filter: the list it shipped
        # in utils.cc until May 2026, now its component's global rule), plus Instagram's
        # share ids, which Brave strips on instagram.com only. Not `mkt_tok`: Brave keeps
        # it on unsubscribe pages, which need it (brave-browser#9018).
        "default": ["__hsfp", "__hssc", "__hstc", "__s", "_bhlid", "_branch_match_id",
                    "_branch_referrer", "_gl", "_hsenc", "_openstat", "at_recipient_id",
                    "at_recipient_list", "bbeml", "bsft_clkid", "bsft_uid", "dclid", "et_rid",
                    "fb_action_ids", "fb_comment_id", "fbclid", "gclid", "guce_referrer",
                    "guce_referrer_sig", "hsCtaTracking", "igsh", "igshid", "irclickid",
                    "mc_eid", "ml_subscriber", "ml_subscriber_hash", "msclkid", "mtm_cid",
                    "oft_c", "oft_ck", "oft_d", "oft_id", "oft_ids", "oft_k", "oft_lk", "oft_sk",
                    "oly_anon_id", "oly_enc_id", "pk_cid", "rb_clickid", "s_cid", "sc_customer",
                    "sc_eh", "sc_uid", "sfmc_activityid", "sfmc_id", "sms_click", "sms_source",
                    "sms_uph", "srsltid", "ss_email_id", "syclid", "ttclid", "twclid",
                    "unicorn_click_id", "vero_conv", "vero_id", "vgo_ee", "wbraid", "wickedid",
                    "yclid", "ymclid", "ysclid"],
        "supports_pattern": True,
        "desc": "Query parameters taken out of a page's or frame's URL before the request goes out, as Brave's query filter does: the click ids that ad networks and mail campaigns add to links so the next site can tell where you came from (`fbclid`, `gclid`, `msclkid`, ...). The request is redirected to the URL without them; its other parameters, their order and the fragment stay as they were. A parameter goes only as `name=value` with a value. An entry ending in `*` names a prefix: add `utm_*` to drop the `utm_source`-style campaign tags too (not by default, since some sites read them). `[]` turns it off. Takes URL patterns, matched against the URL loaded; a pattern's list replaces the global one for those pages. Only GET navigations; scripts and images keep their URLs.",
    },
    "content.fingerprinting": {
        "type": {"name": "String", "valid_values": ["standard", "strict", "off"]}, "default": "standard", "supports_pattern": True,
        "desc": "Disguise what a page can read to tell this browser apart from others, as Brave's fingerprinting protection does. `standard`: what a page reads back from a canvas (`toDataURL`, `toBlob`, `getImageData`), from WebGL (`readPixels`) and from Web Audio (an `AudioBuffer`'s samples, an analyser's data) carries a little noise no one sees or hears, the GPU's model is left out of WebGL's renderer string, `navigator.hardwareConcurrency` and `navigator.deviceMemory` report a value at or below the real one, and `navigator.userAgentData.getHighEntropyValues` reports versions without their minor numbers. The noise is the same for one site (registrable domain) in all its tabs and frames, different for every other site and new at every start (and in every private tab), so sites cannot recognise you across sites or runs by it. `strict` also gives WebGL a generic vendor and renderer, reports the window's size as the screen's and the window at the screen's corner, removes `navigator.getBattery` and lists one media device per kind before a permission. `off` leaves pages alone. Takes URL patterns, matched against the page in the tab (its frames follow it) on scheme, host and port. Applies to pages loaded after a change. `ermine://security` shows the level of each open page.",
    },
    "passwords.save": {
        "type": "Bool", "default": True, "supports_pattern": True,
        "desc": "Offer to save a login when a form with a password is submitted: Ermine asks \"Save password for USER on HOST?\" (`y` saves, `n` not now, `N` never for this site) and keeps the password in the operating system's secret store (the macOS Keychain, the Secret Service of GNOME Keyring or KWallet on Linux), with the origin (scheme, host and port of the form's frame) and the username. A known username with another password asks to update it. Only on https pages and http pages of this machine (`localhost`, `127.0.0.1`), never in private tabs. `false` never asks; `:password-save` still saves the focused form. Takes URL patterns. Saved logins are filled only on a key press (`:password-fill`, `<Ctrl-Shift-L>`), into a frame of the login's exact origin; `ermine://passwords` lists and deletes them.",
    },
    "content.https_upgrade": {
        "type": "Bool", "default": True, "supports_pattern": True,
        "desc": "Load a page asked for as `http://` (typed, a link, a bookmark, a redirect) over `https://` first: Chromium's HTTPS-Upgrades. When that fails (no connection, a certificate or TLS error, no answer within 3 seconds) or the server sends it back to `http://`, the `http://` page loads, and that host stays on http until Ermine restarts. Never upgraded: `localhost` and loopback addresses, names without a public suffix (`*.local`, `*.internal`, `*.lan`, single-label intranet names), private, link-local and shared addresses, and URLs with a port other than 80. Only top-level navigations. Takes URL patterns, without paths: `false` for a site keeps it on http (a pattern cannot turn the upgrade on for a site while it is off globally).",
    },
    "content.viewer.json": {
        "type": "Bool", "default": True, "supports_pattern": True,
        "desc": "Show JSON documents (`application/json`, `text/json`, `*+json`) pretty-printed: indented, coloured, objects and arrays collapsible, http(s) URLs as links. The page stays in its own origin and keeps its text: the Raw checkbox at the top shows it as served. Takes URL patterns. Documents over 5 MB stay raw. Applies to pages loaded after a change.",
    },
    "content.viewer.markdown": {
        "type": "Bool", "default": True, "supports_pattern": True,
        "desc": "Show Markdown documents (`text/markdown`, `text/x-markdown`, and `text/plain` whose path ends in `.md` or `.markdown`, such as raw.githubusercontent.com and `file://` READMEs) rendered: headings, lists, tables, code. Raw HTML in the document is shown as text, and `javascript:`, `data:` and `file:` links as their text. The Raw checkbox at the top shows the text as served. Takes URL patterns. Documents over 1 MB stay raw. Applies to pages loaded after a change.",
    },
    "tabs.discard.after": {
        "type": {"name": "Int", "minval": 0}, "default": 30, "supports_pattern": True,
        "desc": "Minutes a background pane may go unused before Ermine discards it to give its memory back: its web view and renderer process close, it keeps its place, title and name in the tab bar (dimmed) and `ermine://tabs`, and showing it again reloads its URL. Under memory pressure the least recently used background pane goes at once. Never discarded: the panes of a window's current tab, pinned tabs, private tabs, pages using the camera, microphone or screen, playing media or holding form edits, downloading, or with DevTools open. `0` never discards (also under pressure); takes URL patterns, so `0` for a site exempts it. Back/forward history does not survive a discard.",
    },
    "extras.enabled": {
        "type": "Bool", "default": True, "restart": True,
        "desc": "Offer the commands of the `ermine-extras` script that ships with Ermine: `:jump` (a fuzzy picker over every tab, pane and bookmark), `:pr` (your open pull requests, through `gh`) and `:term` (a terminal in the local clone of the GitHub repository on the page), bound to `<Space>o`, `<Space>p` and `<Space>T` where those keys are free. The script starts at the first use of one of them and exits after 10 minutes without one, so it costs no process while unused. Skipped when a `startup` entry runs an `ermine-extras` of its own (which then runs as long as Ermine). Its configuration is `extras.toml` in the Ermine home directory. Applies at the next start.",
    },
    "chromium.components.enabled": {
        "type": "Bool", "default": False, "restart": True,
        "desc": "Let Chromium's component updater ask Google (`update.googleapis.com`) at every start for the components Chrome downloads after it is installed: Widevine (DRM video, needed by Netflix, Spotify's web player and the like), the certificate revocation list (CRLSet), Certificate Transparency's log list, and about twenty more. Off (the default since 2.0.0), nothing is asked and nothing downloaded: Chromium uses what it was built with, which is as fresh as Ermine's CEF, and DRM video does not play. Applies at the next start.",
    },
    "chromium.update_check.enabled": {
        "type": "Bool", "default": False,
        "desc": "Once a day, some seconds after the first page has loaded, ask Google's version history API (`versionhistory.googleapis.com`, a request of under a kilobyte) which Chrome stable releases for this platform are newer than the Chromium Ermine runs on. When there are, the statusbar says so once a day (a security update of the same major, or a newer major) and `ermine://version` shows the latest stable release: the cue to update Ermine, or to ask for a release that carries it. Nothing else is sent; the answer is kept in `cache/chromium-check.json`. Failures (offline, a timeout) are logged at debug level only. Off by default since 2.0.0: a request to Google is opt-in, and Ermine's own releases follow Chromium's security releases (`cargo xtask cef-check`).",
    },
    "content.retention.forget_after": {
        "type": {"name": "Int", "minval": 0}, "default": 0,
        "desc": "Minutes after a site's last page closed before Ermine forgets the site: its cookies, its site storage (local storage, IndexedDB, Cache Storage, service workers and the rest of what a site stores) and its history rows. A site is one registrable domain (`mail.example.com` and `www.example.com` are `example.com`); it stays while a page of it is open in a tab that is not private, and its clock starts again when it closes again. Cookies of sites that never had a page of their own (third-party frames) go once they have not been read for as long. Hosts on `content.retention.keep` are never forgotten. At startup, and when the setting is turned on, sites not kept and not open whose last visit is older are forgotten at once. `0` (the default) forgets nothing: Ermine keeps every site's cookies, storage and history until they expire or you forget them; with a value set, every site not on `content.retention.keep` (Google's sign-in among them) is signed out that long after its last tab closed. The HTTP cache is shared by all sites and stays. `ermine://retention` lists what is pending and what was forgotten; `:retention-forget` forgets now.",
    },
    "content.retention.keep": {
        "type": {"name": "List", "valtype": "String"}, "default": [],
        "desc": "Domains whose cookies, site storage and history `content.retention.forget_after` never forgets (only while it is set; it is off by default, and then nothing is forgotten and this list does nothing): `github.com` keeps github.com and every subdomain of it (`.github.com` and `*.github.com` mean the same), `gist.github.com` only that host and its subdomains. Keep the sign-in hosts of a corporate single sign-on (`microsoftonline.com`, `office.com`, the identity provider, the company's domains), or every wipe signs you out; for Google, `google.com` and `youtube.com`.",
    },
    "window.fullscreen": {
        "type": "Bool", "default": False,
        "desc": "Open every window fullscreen: the first one at startup and new ones (`:open -w`, a restored session). On macOS that is the system's full-screen mode, the window in its own Space. `:fullscreen` still toggles it; Escape does not leave it (`fullscreen --leave` leaves only fullscreen a page asked for). Applies to windows opened after a change.",
    },
    "window.single": {
        "type": "Bool", "default": True,
        "desc": "Keep Ermine to one window: whatever would open another opens as a tab of it instead. That is `:open -w` and the other `-w`/`--window` flags (`tab-clone`, `undo`, `back`, `forward`, `navigate`, `help`, `bookmark-load`, `quickmark-load`), `new_instance_open_target = window` and `private-window` (a private tab), RPC `tab.open` with `window: \"new\"`, and `:tab-give` without a window id (the tab stays where it is). A session saved with several windows is restored into the one window: its active window's tabs first, then each other window's tabs in their saved order, none dropped; saved again, it is a one-window session. On by default since 3.0.0; with it off `-w` opens windows again. Windows that are open when the setting is turned on stay until they are closed.",
    },
    "colors.theme": {
        # The names are `THEMES` in crates/ermine-core/src/themes.rs (a test compares them).
        "type": {"name": "String", "valid_values": ["ermine", "light", "catppuccin-mocha", "catppuccin-latte", "gruvbox-dark", "gruvbox-light", "nord", "tokyo-night"]},
        "default": "ermine",
        "desc": "The colour theme of the tab bar, status bar, completion, keyhint, prompts, messages and hint labels, and of the `ermine://` pages: `ermine` (the dark default), `light`, `catppuccin-mocha`, `catppuccin-latte`, `gruvbox-dark`, `gruvbox-light`, `nord` or `tokyo-night`. A theme paints only what you did not set: a `colors.*` value from config.toml, autoconfig.toml or `:set` wins over it. `ermine://themes` shows each theme and switches with a click. Applies at once.",
    },
    "content.safety.lists": {
        "type": {"name": "List", "valtype": "Url"}, "default": ["https://malware-filter.gitlab.io/malware-filter/phishing-filter.txt", "https://malware-filter.gitlab.io/malware-filter/urlhaus-filter-online.txt"],
        "desc": "Block lists of known phishing and malware sites: a page whose host or URL is listed is stopped before it loads and the warning page (`ermine://warning`) says which list named it; frames, scripts and images from a listed host are cancelled silently. The defaults are malware-filter's phishing list (OpenPhish, PhishTank) and its list of the URLhaus malware URLs that are online. Lists in adblock syntax (`||host^`, `||host/path^`), hosts files and plain host or URL lists are read; wildcard rules are skipped. `:adblock-update` downloads them (with the ad block lists), and so does a start whose lists are more than a day old; they are kept in `safety-lists.dat` in the Ermine home directory. `[]` turns the check off. `ermine://security` shows each list's entries and age.",
    },
    "content.safety.lookalike": {
        "type": "Bool", "default": True, "supports_pattern": True,
        "desc": "Warn before loading a site whose domain imitates another: letters that pass for others (`rnicrosoft.com`, `g00gle.com`, a Cyrillic `а` in `pаypal.com`), a name that mixes alphabets, or one letter away from a name of six letters or more (`micosoft.com`). The names compared with are about 150 commonly impersonated domains (Microsoft, Google, Apple, Amazon, PayPal, GitHub, banks, Okta, DocuSign, Dropbox, social networks), the sites you visited five times or more, and `content.retention.keep`. A domain you visited before, one in `content.safety.allow` and the same name on another ending (`google.de`) are never warned about. Takes URL patterns, matched against the URL loaded.",
    },
    "content.safety.signin": {
        "type": "Bool", "default": True, "supports_pattern": True,
        "desc": "Warn when a page dressed as Microsoft's sign-in (two of: its sign-in form, files from Microsoft's sign-in servers, its logo, its \"Sign in to your account\" title, one of them the form or the files) is on a host that is not Microsoft's, before you type into it. Microsoft's sign-in hosts (`login.microsoftonline.com`, `login.live.com`, `*.b2clogin.com`, ...), Microsoft's own domains, Okta and ADFS (`/adfs/` paths) and `content.safety.signin_hosts` are never warned about. Takes URL patterns, matched against the page in the tab.",
    },
    "content.safety.signin_hosts": {
        "type": {"name": "List", "valtype": "String"}, "default": [],
        "desc": "Your organisation's own sign-in hosts, which may look like Microsoft's sign-in page and are not warned about by `content.safety.signin`: a custom domain of Entra External ID or Azure AD B2C, an ADFS or Okta host on a company domain. Each entry is a domain with its subdomains (`login.contoso.com`, `contoso.com`). Block lists never stop them either.",
    },
    "content.safety.clipboard": {
        "type": "Bool", "default": True, "supports_pattern": True,
        "desc": "Guard the clipboard against pages: a page may copy only while you are interacting with it (a click or a key, Chromium's user activation), and a copy whose text is a command for the Run box or a terminal (`powershell`, `mshta`, `cmd /c`, a download piped into a shell, a command ending in an \"I am not a robot\" comment) is taken back and the page replaced by the warning page; this is how \"paste this to verify you are human\" (ClickFix) attacks start. Ordinary copy buttons (a URL, a code snippet) keep working. Takes URL patterns, matched against the page in the tab.",
    },
    "content.safety.allow": {
        "type": {"name": "List", "valtype": "String"}, "default": [],
        "desc": "Hosts no phishing or malware warning stops: not the block lists, not the look-alike, sign-in or clipboard checks. Each entry is a domain with its subdomains. The warning page's \"Always allow this site\" adds the page's host here (in `autoconfig.toml`).",
    },
    "downloads.bar.keep_finished": {
        "type": {"name": "Int", "minval": 0}, "default": 4000,
        "desc": "Milliseconds a finished download's row stays in the downloads bar before it leaves by itself; a failed or canceled row stays three times as long, to be noticed. The bar takes no room once its last row has gone. Only the row goes: the download stays in the list for the `download-*` commands (`downloads.remove_finished`). `0`: a row leaves as its download finishes; at most a day (`86400000`). Running downloads keep their rows until you hide the bar: `xd` (`download-bar-toggle`), Escape in normal mode or the bar's ✕; they go on in the background, the statusbar shows how many run, and the bar comes back for a new download or a failure.",
    },
}

# Types whose allowed values live in qutebrowser/config/configtypes.py, not in the YAML.
ENUMS = {
    "Position": ["top", "bottom", "left", "right"],
    "VerticalPosition": ["top", "bottom"],
    "NewTabPosition": ["prev", "next", "first", "last"],
    "SelectOnRemove": ["prev", "next", "last-used"],
    "ConfirmQuit": ["always", "multiple-tabs", "downloads", "never"],
    "IgnoreCase": ["true", "false", "smart"],
    "LogLevel": ["vdebug", "debug", "info", "warning", "error", "critical"],
    "TextAlignment": ["left", "right", "center"],
    "ElidePosition": ["left", "right", "middle", "none"],
    "ColorSystem": ["rgb", "hsv", "hsl", "none"],
}

def rs_str(s):
    s = str(s)
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n") + '"'

def first_para(desc):
    desc = (desc or "").strip()
    return desc.split("\n\n")[0].replace("\n", " ").strip()

def type_info(t):
    """-> (name, elem, valid, min, max, none_ok)"""
    if t is None:
        return ("String", "", [], None, None, False)
    if isinstance(t, str):
        return (t, "", list(ENUMS.get(t, [])), None, None, False)
    name = t.get("name", "String")
    valid = list(ENUMS.get(name, []))
    for v in t.get("valid_values", []) or []:
        if isinstance(v, dict):
            valid.extend(v.keys())
        else:
            valid.append(v)
    elem = ""
    sub = t.get("valtype") or t.get("elemtype")
    if sub is not None:
        sn, _, svalid, smin, smax, _ = type_info(sub)
        elem = sn
        if not valid:
            valid = svalid
        if t.get("minval") is None and smin is not None:
            t["minval"] = smin
        if t.get("maxval") is None and smax is not None:
            t["maxval"] = smax
    def num(x):
        if x is None or (isinstance(x, str) and x.startswith("maxint")):
            return None
        return float(x)
    return (name, elem, [str(v) for v in valid], num(t.get("minval")), num(t.get("maxval")),
            bool(t.get("none_ok", False)))

def value_lit(v):
    if v is None:
        return "Value::Null"
    if isinstance(v, bool):
        return f"Value::Bool({str(v).lower()})"
    if isinstance(v, int):
        return f"Value::Int({v})"
    if isinstance(v, float):
        return f"Value::Float({v!r})"
    if isinstance(v, str):
        return f"Value::Str({rs_str(v)}.into())"
    if isinstance(v, list):
        return "Value::List(vec![" + ", ".join(value_lit(x) for x in v) + "])"
    if isinstance(v, dict):
        return "Value::Dict(vec![" + ", ".join(f"({rs_str(k)}.into(), {value_lit(x)})" for k, x in v.items()) + "])"
    raise TypeError(type(v))

def main(path):
    data = yaml.safe_load(open(path))
    specs, defaults = [], []
    for name, body in list(data.items()) + list(EXTRA.items()):
        if name in SKIP or not isinstance(body, dict) or "type" not in body:
            continue
        tname, elem, valid, mn, mx, none_ok = type_info(body.get("type"))
        opt = lambda x: "None" if x is None else f"Some({x!r})"
        specs.append(
            "    SettingSpec {\n"
            f"        name: {rs_str(name)},\n"
            f"        ty: {rs_str(tname)},\n"
            f"        elem: {rs_str(elem)},\n"
            f"        valid: &[{', '.join(rs_str(v) for v in valid)}],\n"
            f"        min: {opt(mn)},\n"
            f"        max: {opt(mx)},\n"
            f"        none_ok: {str(none_ok).lower()},\n"
            f"        supports_pattern: {str(bool(body.get('supports_pattern', False))).lower()},\n"
            f"        restart: {str(bool(body.get('restart', False))).lower()},\n"
            f"        desc: {rs_str(desc_for(name, first_para(body.get('desc'))))},\n"
            "    },"
        )
        default = OVERRIDES.get(name, body.get('default'))
        defaults.append(f"        {rs_str(name)} => {value_lit(default)},")
    out = [
        "//! qutebrowser's settings (generated by tools/gen-settings.py from `configdata.yml`).",
        "//! Names, types and defaults are qutebrowser's so a config.toml reads the same way.",
        "",
        "use crate::config::Value;",
        "",
        "/// One setting: its qutebrowser type name, element type for lists/dicts, allowed",
        "/// values, numeric bounds and whether per-URL-pattern overrides are supported.",
        "#[derive(Debug, Clone, Copy)]",
        "pub struct SettingSpec {",
        "    pub name: &'static str,",
        "    pub ty: &'static str,",
        "    pub elem: &'static str,",
        "    pub valid: &'static [&'static str],",
        "    pub min: Option<f64>,",
        "    pub max: Option<f64>,",
        "    pub none_ok: bool,",
        "    pub supports_pattern: bool,",
        "    pub restart: bool,",
        "    pub desc: &'static str,",
        "}",
        "",
        "/// All settings: qutebrowser's in configdata.yml order, then Ermine's own (`EXTRA` in",
        "/// tools/gen-settings.py: `auth.*`, `panes.*`, ...).",
        "pub static SETTINGS: &[SettingSpec] = &[",
        *specs,
        "];",
        "",
        "/// The default value of a setting, or None for an unknown name.",
        "#[rustfmt::skip]",
        "pub fn default_value(name: &str) -> Option<Value> {",
        "    Some(match name {",
        *defaults,
        "        _ => return None,",
        "    })",
        "}",
        "",
    ]
    # Emit rustfmt's layout so a regenerated file passes `cargo fmt --check` (CI) unchanged;
    # `default_value` carries `#[rustfmt::skip]` and keeps one arm per line.
    src = "\n".join(out)
    fmt = subprocess.run(["rustfmt", "--edition", "2024"], input=src, capture_output=True, text=True)
    if fmt.returncode != 0:
        sys.exit(f"rustfmt failed:\n{fmt.stderr}")
    sys.stdout.write(fmt.stdout)

main(sys.argv[1])
