# Settings

Generated from `crates/ermine-core/src/settings.rs` by `crates/ermine-core/src/docs.rs`; do not edit by hand.
Regenerate with `ERMINE_BLESS_DOCS=1 cargo test -p ermine-core docs`.

Every setting, with qutebrowser's names, types and defaults (Ermine's start page `ermine://start` is the one changed default). Settings marked **Ermine** are Ermine's own. Write them in `~/.ermine/config.toml` or change them with `:set` (`docs/CONFIG.md`). Defaults are shown as TOML; `null` means unset. `config.example.toml`, which Ermine keeps next to `config.toml`, lists the same settings commented out at their defaults, ready to copy.

Ermine accepts every qutebrowser setting so a qutebrowser configuration loads, but it does not act on all of them: those marked **No effect in Ermine** are accepted and ignored (the `qt.*` settings and `backend` describe QtWebEngine; others are not implemented yet), and `:set` and `ermine --check-config` say so. Settings that say "needs a restart" or "applies in new tabs" take effect then, not at once. `:help SETTING` and `ermine://settings` show the same descriptions in the browser.

## Sections

[general](#general) · [search](#search) · [session](#session) · [qt](#qt) · [auto_save](#auto_save) · [content](#content) · [completion](#completion) · [downloads](#downloads) · [editor](#editor) · [fileselect](#fileselect) · [hints](#hints) · [input](#input) · [keyhint](#keyhint) · [messages](#messages) · [prompt](#prompt) · [scrolling](#scrolling) · [spellcheck](#spellcheck) · [statusbar](#statusbar) · [tabs](#tabs) · [url](#url) · [window](#window) · [zoom](#zoom) · [colors](#colors) · [fonts](#fonts) · [bindings](#bindings) · [logging](#logging) · [auth](#auth) · [panes](#panes) · [passwords](#passwords) · [extras](#extras) · [chromium](#chromium)

## general

### aliases

Aliases for commands. The keys of the given dictionary are the aliases, while the values are the commands they map to.

- Type: `Dict of Command`
- Default: `{ q = "close", qa = "quit", w = "session-save", wq = "quit --save", wqa = "quit --save" }`
- May be `null`

### confirm_quit

Require a confirmation before quitting the application.

- Type: `ConfirmQuit`
- Default: `["never"]`
- Values: `always`, `multiple-tabs`, `downloads`, `never`

### history_gap_interval

Maximum time (in minutes) between two history items for them to be considered being from the same browsing session. Items with less time between them are grouped when being displayed in `:history`. Use -1 to disable separation.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Int`
- Default: `30`

### changelog_after_upgrade

When to show a changelog after Ermine was upgraded.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `String`
- Default: `"minor"`
- Values: `major`, `minor`, `patch`, `never`

### new_instance_open_target

How to open links in an existing instance if a new one is launched. This happens when e.g. opening a link from a terminal. See `new_instance_open_target_window` to customize in which window the link is opened in.

- Type: `String`
- Default: `"tab"`
- Values: `tab`, `tab-bg`, `tab-silent`, `tab-bg-silent`, `window`, `private-window`

### new_instance_open_target_window

Which window to choose when opening links as new tabs. When `new_instance_open_target` is set to `window`, this is ignored.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `String`
- Default: `"last-focused"`
- Values: `first-opened`, `last-opened`, `last-focused`, `last-visible`

### backend

Backend to use to display websites. Accepted so qutebrowser configs load; Ermine always renders with Chromium (CEF) and ignores it.

**No effect in Ermine**: Qt only: Ermine runs Chromium through CEF, not QtWebEngine.

- Type: `String`
- Default: `"webengine"`
- Values: `webengine`, `webkit`
- Needs a restart

## search

### search.ignore_case

When to find text on a page case-insensitively.

- Type: `IgnoreCase`
- Default: `"smart"`
- Values: `true`, `false`, `smart`

### search.incremental

Find text on a page incrementally, renewing the search for each typed character.

- Type: `Bool`
- Default: `true`

### search.wrap

Wrap around at the top and bottom of the page when advancing through text matches using `:search-next` and `:search-prev`.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Bool`
- Default: `true`

### search.wrap_messages

Display messages when advancing through text matches at the top and bottom of the page, e.g. `Search hit TOP`.

- Type: `Bool`
- Default: `true`

## session

### session.default_name

Name of the session to save by default. If this is set to null, the session which was last loaded is saved.

- Type: `SessionName`
- Default: `null`
- May be `null`

### session.lazy_restore

Load a restored tab as soon as it takes focus.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Bool`
- Default: `false`

## qt

### qt.args

Additional arguments to pass to Qt, without leading `--`. With QtWebEngine, some Chromium arguments (see https://peter.sh/experiments/chromium-command-line-switches/ for a list) will work.

**No effect in Ermine**: Qt only: Ermine runs Chromium through CEF, not QtWebEngine.

- Type: `List of String`
- Default: `[]`
- May be `null`; needs a restart

### qt.environ

Additional environment variables to set. Setting an environment variable to null/None will unset it.

**No effect in Ermine**: Qt only: Ermine runs Chromium through CEF, not QtWebEngine.

- Type: `Dict of String`
- Default: `{}`
- May be `null`; needs a restart

### qt.force_software_rendering

Force software rendering for QtWebEngine. This is needed for QtWebEngine to work with Nouveau drivers and can be useful in other scenarios related to graphic issues.

**No effect in Ermine**: Qt only: Ermine runs Chromium through CEF, not QtWebEngine.

- Type: `String`
- Default: `"none"`
- Values: `software-opengl`, `qt-quick`, `chromium`, `none`
- Needs a restart

### qt.force_platform

Force a Qt platform to use. This sets the `QT_QPA_PLATFORM` environment variable and is useful to force using the XCB plugin when running QtWebEngine on Wayland.

**No effect in Ermine**: Qt only: Ermine runs Chromium through CEF, not QtWebEngine.

- Type: `String`
- Default: `null`
- May be `null`; needs a restart

### qt.force_platformtheme

Force a Qt platformtheme to use. This sets the `QT_QPA_PLATFORMTHEME` environment variable which controls dialogs like the filepicker. By default, Qt determines the platform theme based on the desktop environment.

**No effect in Ermine**: Qt only: Ermine runs Chromium through CEF, not QtWebEngine.

- Type: `String`
- Default: `null`
- May be `null`; needs a restart

### qt.chromium.process_model

Which Chromium process model to use, read at start. `process-per-site` (Ermine's default): the tabs of one site share a renderer process, so fewer processes, threads and memory; a crash or a busy page there affects that site's other tabs. `process-per-site-instance`: a renderer per tab, the default before 1.7.0. Site isolation stays on in both: a renderer only ever holds pages of one site. `single-process` is refused (CEF does not support it).

- Type: `String`
- Default: `"process-per-site"`
- Values: `process-per-site-instance`, `process-per-site`, `single-process`
- Needs a restart

### qt.chromium.low_end_device_mode

When to use Chromium's low-end device mode. This improves the RAM usage of renderer processes, at the expense of performance.

- Type: `String`
- Default: `"auto"`
- Values: `always`, `auto`, `never`
- Needs a restart

### qt.chromium.sandboxing

What sandboxing mechanisms in Chromium to use. Chromium has various sandboxing layers, which should be enabled for normal browser usage. Mainly for testing and development, it's possible to disable individual sandboxing layers via this setting. Open `chrome://sandbox` to see the current sandbox status. Changing this setting is only recommended if you know what you're doing, as it **disables one of Chromium's security layers**. To avoid sandboxing being accidentally disabled persistently, this setting can only be set via `config.py`, not via `:set`. See the Chromium documentation for more details: - https://chromium.googlesource.com/chromium/src/\+/HEAD/sandbox/linux/README.md[Linux] - https://chromium.googlesource.com/chromium/src/\+/HEAD/docs/design/sandbox.md[Windows] - https://chromium.googlesource.com/chromium/src/\+/HEAD/sandbox/mac/README.md[Mac] - https://chromium.googlesource.com/chromium/src/\+/HEAD/docs/design/sandbox_faq.md[FAQ (Windows-centric)]

**No effect in Ermine**: Qt only: Ermine runs Chromium through CEF, not QtWebEngine.

- Type: `String`
- Default: `"enable-all"`
- Values: `enable-all`, `disable-seccomp-bpf`, `disable-all`
- Needs a restart

### qt.chromium.experimental_web_platform_features

Enables Web Platform features that are in development. This passes the `--enable-experimental-web-platform-features` flag to Chromium. By default, this is enabled with Qt 5 to maximize compatibility despite an aging Chromium base.

**No effect in Ermine**: Qt only: Ermine runs Chromium through CEF, not QtWebEngine.

- Type: `String`
- Default: `"auto"`
- Values: `always`, `auto`, `never`
- Needs a restart

### qt.highdpi

Turn on Qt HighDPI scaling. This is equivalent to setting QT_ENABLE_HIGHDPI_SCALING=1 (Qt &gt;= 5.14) in the environment. It's off by default as it can cause issues with some bitmap fonts. As an alternative to this, it's possible to set font sizes and the `zoom.default` setting.

**No effect in Ermine**: Qt only: Ermine runs Chromium through CEF, not QtWebEngine.

- Type: `Bool`
- Default: `false`
- Needs a restart

### qt.workarounds.remove_service_workers

Delete the QtWebEngine Service Worker directory on every start. This workaround can help with certain crashes caused by an unknown QtWebEngine bug related to Service Workers. Those crashes happen seemingly immediately on Windows; after one hour of operation on other systems. Note however that enabling this option *can lead to data loss* on some pages (as Service Worker data isn't persisted) and will negatively impact start-up time.

**No effect in Ermine**: Qt only: Ermine runs Chromium through CEF, not QtWebEngine.

- Type: `Bool`
- Default: `false`

### qt.workarounds.locale

Work around locale parsing issues in QtWebEngine 5.15.3. With some locales, QtWebEngine 5.15.3 is unusable without this workaround. In affected scenarios, QtWebEngine will log "Network service crashed, restarting service." and only display a blank page. However, It is expected that distributions shipping QtWebEngine 5.15.3 follow up with a proper fix soon, so it is disabled by default.

**No effect in Ermine**: Qt only: Ermine runs Chromium through CEF, not QtWebEngine.

- Type: `Bool`
- Default: `false`

### qt.workarounds.disable_accelerated_2d_canvas

Disable accelerated 2d canvas to avoid graphical glitches. On some setups graphical issues can occur on sites like Google sheets and PDF.js. These don't occur when accelerated 2d canvas is turned off, so we do that by default. So far these glitches only occur on some Intel graphics devices.

**No effect in Ermine**: Qt only: Ermine runs Chromium through CEF, not QtWebEngine.

- Type: `String`
- Default: `"auto"`
- Values: `always`, `auto`, `never`
- Needs a restart

### qt.workarounds.disable_hangouts_extension

Disable the Hangouts extension. The Hangouts extension provides additional APIs for Google domains only. Hangouts has been replaced with Meet, which appears to work without this extension. Note this setting gets ignored and the Hangouts extension is always disabled to avoid crashes on Qt 6.5.0 to 6.5.3 if dark mode is enabled, as well as on Qt 6.6.0 and Qt 6.11.0.

**No effect in Ermine**: Qt only: Ermine runs Chromium through CEF, not QtWebEngine.

- Type: `Bool`
- Default: `false`
- Needs a restart

### qt.workarounds.disable_accessibility

Disable accessibility to avoid crashes on Qt 6.10.1.

**No effect in Ermine**: Qt only: Ermine runs Chromium through CEF, not QtWebEngine.

- Type: `String`
- Default: `"auto"`
- Values: `always`, `auto`, `never`
- Needs a restart

## auto_save

### auto_save.interval

Time interval (in milliseconds) between auto-saves of config/cookies/etc.

- Type: `Int`
- Default: `15000`
- Minimum: 0

### auto_save.session

Always restore open sites when Ermine is reopened. Without this option set, `:wq` (`:quit --save`) needs to be used to save open tabs (and restore them), while quitting Ermine in any other way will not save/restore the session. By default, this will save to the session which was last loaded. This behavior can be customized via the `session.default_name` setting.

- Type: `Bool`
- Default: `false`

## content

### content.autoplay

Automatically start playing `<video>` elements.

- Type: `Bool`
- Default: `true`
- Per-site (`[[pattern]]`, `:set -u`); needs a restart

### content.cache.size

Size (in bytes) of the HTTP network cache. Null to use the default value. With QtWebEngine, the maximum supported value is 2147483647 (~2 GB).

- Type: `Int`
- Default: `null`
- Minimum: 0
- May be `null`; needs a restart

### content.canvas_reading

Allow websites to read canvas elements. Note this is needed for some websites to work properly. On QtWebEngine &lt; 6.6, this setting requires a restart and does not support URL patterns, only the global setting is applied.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Bool`
- Default: `true`
- Per-site (`[[pattern]]`, `:set -u`)

### content.cache.maximum_pages

Maximum number of pages to hold in the global memory page cache. The page cache allows for a nicer user experience when navigating forth or back to pages in the forward/back history, by pausing and resuming up to _n_ pages. For more information about the feature, please refer to: https://webkit.org/blog/427/webkit-page-cache-i-the-basics/

**No effect in Ermine**: QtWebKit only.

- Type: `Int`
- Default: `0`
- Minimum: 0

### content.cache.appcache

Enable support for the HTML 5 web application cache feature. An application cache acts like an HTTP cache in some sense. For documents that use the application cache via JavaScript, the loader engine will first ask the application cache for the contents, before hitting the network.

**No effect in Ermine**: Chromium no longer has the feature.

- Type: `Bool`
- Default: `true`
- Per-site (`[[pattern]]`, `:set -u`)

### content.cookies.accept

Which cookies to accept. `no-3rdparty` (Ermine's default): a page's own site sets and reads cookies, the sites it embeds (frames, scripts, images from elsewhere) get none, which is how a tracker follows you across sites (Chromium's third-party cookie blocking); `no-unknown-3rdparty` is the same. `all`: the embedded sites get theirs too. `never`: no cookies at all. Takes URL patterns, matched against the page in the tab (the top-level site): `all` for a site lets the sites its pages embed use their cookies there, which sign-ins that run in a frame need (Microsoft Teams, Outlook and SharePoint: docs/CONFIG.md, "Third-party cookies"); `never` for a site refuses its own cookies. A pattern cannot block third-party cookies on one site while the global value is `all`. Applies to pages loaded after a change.

- Type: `String`
- Default: `"no-3rdparty"`
- Values: `all`, `no-3rdparty`, `no-unknown-3rdparty`, `never`
- Per-site (`[[pattern]]`, `:set -u`)

### content.cookies.store

Store cookies.

- Type: `Bool`
- Default: `true`

### content.default_encoding

Default encoding to use for websites. The encoding must be a string describing an encoding such as _utf-8_, _iso-8859-1_, etc.

- Type: `String`
- Default: `"iso-8859-1"`

### content.unknown_url_scheme_policy

How navigation requests to URLs with unknown schemes are handled.

**No effect in Ermine**: Qt only: Ermine runs Chromium through CEF, not QtWebEngine.

- Type: `String`
- Default: `"allow-from-user-interaction"`
- Values: `disallow`, `allow-from-user-interaction`, `allow-all`
- Per-site (`[[pattern]]`, `:set -u`)

### content.fullscreen.window

Limit fullscreen to the browser window (does not expand to fill the screen).

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Bool`
- Default: `false`

### content.fullscreen.overlay_timeout

Set fullscreen notification overlay timeout in milliseconds. If set to 0, no overlay will be displayed.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Int`
- Default: `3000`
- Minimum: 0

### content.desktop_capture

Allow websites to share screen content.

- Type: `BoolAsk`
- Default: `"ask"`
- Per-site (`[[pattern]]`, `:set -u`)

### content.dns_prefetch

Try to pre-fetch DNS entries to speed up browsing.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Bool`
- Default: `true`
- Per-site (`[[pattern]]`, `:set -u`)

### content.frame_flattening

Expand each subframe to its contents. This will flatten all the frames to become one scrollable page.

**No effect in Ermine**: QtWebKit only.

- Type: `Bool`
- Default: `false`
- Per-site (`[[pattern]]`, `:set -u`)

### content.prefers_reduced_motion

Request websites to minimize non-essentials animations and motion. This results in the `prefers-reduced-motion` CSS media query to evaluate to `reduce` (rather than `no-preference`). On Windows, if this setting is set to False, the system-wide animation setting is considered.

- Type: `Bool`
- Default: `false`
- Needs a restart

### content.site_specific_quirks.enabled

Enable quirks (such as faked user agent headers) needed to get specific sites to work properly.

**No effect in Ermine**: qutebrowser's own machinery, which Ermine does not have.

- Type: `Bool`
- Default: `true`
- Needs a restart

### content.site_specific_quirks.skip

Disable a list of named quirks.

**No effect in Ermine**: qutebrowser's own machinery, which Ermine does not have.

- Type: `FlagList`
- Default: `[]`
- Values: `ua-google`, `ua-googledocs`, `ua-gnome-gitlab`, `js-whatsapp-web`, `js-discord`, `js-string-replaceall`, `js-array-at`, `misc-krunker`, `misc-mathml-darkmode`
- May be `null`

### content.geolocation

Allow websites to request geolocations.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `BoolAsk`
- Default: `"ask"`
- Per-site (`[[pattern]]`, `:set -u`)

### content.mouse_lock

Allow websites to lock your mouse pointer.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `BoolAsk`
- Default: `"ask"`
- Per-site (`[[pattern]]`, `:set -u`)

### content.headers.accept_language

Value to send in the `Accept-Language` header. Note that the value read from JavaScript is always the global value.

- Type: `String`
- Default: `"en-US,en;q=0.9"`
- May be `null`; per-site (`[[pattern]]`, `:set -u`); needs a restart

### content.headers.custom

Custom headers for Ermine HTTP requests.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Dict of String`
- Default: `{}`
- May be `null`; per-site (`[[pattern]]`, `:set -u`)

### content.headers.do_not_track

Value to send in the `DNT` header. When this is set to true, Ermine asks websites to not track your identity. If set to null, the DNT header is not sent at all.

- Type: `Bool`
- Default: `true`
- May be `null`; per-site (`[[pattern]]`, `:set -u`)

### content.headers.referer

When to send the Referer header. The Referer header tells websites from which website you were coming from when visiting them. Note that with QtWebEngine, websites can override this preference by setting the `Referrer-Policy:` header, so that any websites visited from them get the full referer. No restart is needed with QtWebKit.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `String`
- Default: `"same-domain"`
- Values: `always`, `never`, `same-domain`
- Needs a restart

### content.headers.user_agent

User agent to send.

- Type: `FormatString`
- Default: `"Mozilla/5.0 ({os_info}) AppleWebKit/{webkit_version} (KHTML, like Gecko) {upstream_browser_key}/{upstream_browser_version_short} Safari/{webkit_version}"`
- Per-site (`[[pattern]]`, `:set -u`)

### content.blocking.enabled

Enable the ad/host blocker

- Type: `Bool`
- Default: `true`
- Per-site (`[[pattern]]`, `:set -u`)

### content.blocking.hosts.lists

List of URLs to host blocklists for the host blocker.

- Type: `List of Url`
- Default: `["https://raw.githubusercontent.com/StevenBlack/hosts/master/hosts"]`
- May be `null`

### content.blocking.hosts.block_subdomains

Block subdomains of blocked hosts. Note: If only a single subdomain is blocked but should be allowed, consider using `content.blocking.whitelist` instead.

- Type: `Bool`
- Default: `true`

### content.blocking.method

Which method of blocking ads should be used.

- Type: `String`
- Default: `"auto"`
- Values: `auto`, `adblock`, `hosts`, `both`

### content.blocking.adblock.lists

List of URLs to ABP-style adblocking rulesets.

- Type: `List of Url`
- Default: `["https://easylist.to/easylist/easylist.txt", "https://easylist.to/easylist/easyprivacy.txt"]`
- May be `null`

### content.blocking.whitelist

A list of patterns that should always be loaded, despite being blocked by the ad-/host-blocker. Local domains are always exempt from adblocking. Note this whitelists otherwise blocked requests, not first-party URLs. As an example, if `example.org` loads an ad from `ads.example.org`, the whitelist entry could be `https://ads.example.org/*`. If you want to disable the adblocker on a given page, use the `content.blocking.enabled` setting with a URL pattern instead.

- Type: `List of UrlPattern`
- Default: `[]`
- May be `null`

### content.hyperlink_auditing

Enable hyperlink auditing (`<a ping>`).

- Type: `Bool`
- Default: `false`
- Per-site (`[[pattern]]`, `:set -u`); needs a restart

### content.images

Load images automatically in web pages.

- Type: `Bool`
- Default: `true`
- Per-site (`[[pattern]]`, `:set -u`)

### content.javascript.alert

Show javascript alerts.

- Type: `Bool`
- Default: `true`

### content.javascript.clipboard

Allow JavaScript to read from or write to the clipboard. With QtWebEngine, writing the clipboard as response to a user interaction is always allowed. On Qt &lt; 6.8, the `ask` setting is equivalent to `none` and permission needs to be granted manually via this setting.

- Type: `JSClipboardPermission`
- Default: `"ask"`
- Values: `none`, `access`, `access-paste`, `ask`
- Per-site (`[[pattern]]`, `:set -u`); applies in new tabs

### content.javascript.can_close_tabs

Allow JavaScript to close tabs.

- Type: `Bool`
- Default: `false`
- Per-site (`[[pattern]]`, `:set -u`); applies in new tabs

### content.javascript.can_open_tabs_automatically

Allow JavaScript to open new tabs without user interaction.

- Type: `Bool`
- Default: `false`
- Per-site (`[[pattern]]`, `:set -u`)

### content.javascript.enabled

Enable JavaScript.

- Type: `Bool`
- Default: `true`
- Per-site (`[[pattern]]`, `:set -u`)

### content.javascript.log

Log levels to use for JavaScript console logging messages. When a JavaScript message with the level given in the dictionary key is logged, the corresponding dictionary value selects the Ermine logger to use. On QtWebKit, the "unknown" setting is always used. The following levels are valid: `none`, `debug`, `info`, `warning`, `error`.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Dict of String`
- Default: `{ error = "debug", info = "debug", unknown = "debug", warning = "debug" }`
- Values: `none`, `debug`, `info`, `warning`, `error`

### content.javascript.log_message.levels

Javascript message sources/levels to show in the Ermine UI. When a JavaScript message is logged from a location matching the glob pattern given in the key, and is from one of the levels listed as value, it's surfaced as a message in the Ermine UI. By default, errors happening in Ermine internally are shown to the user.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Dict of FlagList`
- Default: `{ "qute:*" = ["error"], "userscript:*" = ["error"], "userscript:GM-*" = [] }`
- Values: `info`, `warning`, `error`
- May be `null`

### content.javascript.log_message.excludes

Javascript messages to *not* show in the UI, despite a corresponding `content.javascript.log_message.levels` setting. Both keys and values are glob patterns, with the key matching the location of the error, and the value matching the error message. By default, the https://web.dev/csp/[Content security policy] violations triggered by Ermine's stylesheet handling are excluded, as those errors are to be expected and can't be easily handled by the underlying code.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Dict of List`
- Default: `{ "userscript:_qute_stylesheet" = ["*Refused to apply inline style because it violates the following Content Security Policy directive: *"] }`
- May be `null`

### content.javascript.modal_dialog

Use the standard JavaScript modal dialog for `alert()` and `confirm()`.

**No effect in Ermine**: QtWebKit only.

- Type: `Bool`
- Default: `false`

### content.javascript.prompt

Show javascript prompts.

- Type: `Bool`
- Default: `true`

### content.javascript.legacy_touch_events

Enables the legacy touch event feature. This affects JS APIs such as: - ontouch* members on window, document, Element - document.createTouch, document.createTouchList - document.createEvent("TouchEvent") Newer Chromium versions have those disabled by default: https://bugs.chromium.org/p/chromium/issues/detail?id=392584 https://groups.google.com/a/chromium.org/g/blink-dev/c/KV6kqDJpYiE

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `String`
- Default: `"never"`
- Values: `always`, `auto`, `never`
- Needs a restart

### content.local_content_can_access_remote_urls

Allow locally loaded documents to access remote URLs.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Bool`
- Default: `false`
- Per-site (`[[pattern]]`, `:set -u`)

### content.local_content_can_access_file_urls

Allow locally loaded documents to access other local URLs.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Bool`
- Default: `true`
- Per-site (`[[pattern]]`, `:set -u`)

### content.local_storage

Enable support for HTML 5 local storage and Web SQL.

- Type: `Bool`
- Default: `true`
- Per-site (`[[pattern]]`, `:set -u`); applies in new tabs

### content.media.audio_capture

Allow websites to record audio.

- Type: `BoolAsk`
- Default: `"ask"`
- Per-site (`[[pattern]]`, `:set -u`)

### content.media.audio_video_capture

Allow websites to record audio and video.

- Type: `BoolAsk`
- Default: `"ask"`
- Per-site (`[[pattern]]`, `:set -u`)

### content.media.video_capture

Allow websites to record video.

- Type: `BoolAsk`
- Default: `"ask"`
- Per-site (`[[pattern]]`, `:set -u`)

### content.netrc_file

Netrc-file for HTTP authentication. If unset, `~/.netrc` is used.

- Type: `File`
- Default: `null`
- May be `null`

### content.notifications.enabled

Allow websites to show notifications.

- Type: `BoolAsk`
- Default: `"ask"`
- Per-site (`[[pattern]]`, `:set -u`)

### content.notifications.presenter

What notification presenter to use for web notifications. Note that not all implementations support all features of notifications: - The `qt` and `systray` options only support showing one notification at the time   and ignore the `tag` option to replace existing notifications. - The `herbe` option only supports showing one notification at the time and doesn't   show icons. - The `messages` option doesn't show icons and doesn't support the `click` and   `close` events.

**No effect in Ermine**: Qt only: Ermine runs Chromium through CEF, not QtWebEngine.

- Type: `String`
- Default: `"auto"`
- Values: `auto`, `qt`, `libnotify`, `systray`, `messages`, `herbe`

### content.notifications.show_origin

Whether to show the origin URL for notifications. Note that URL patterns with this setting only get matched against the origin part of the URL, so e.g. paths in patterns will never match. Note that with the `qt` presenter, origins are never shown.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Bool`
- Default: `true`
- Per-site (`[[pattern]]`, `:set -u`)

### content.pdfjs

Display PDF files via PDF.js in the browser without showing a download prompt. Note that the files can still be downloaded by clicking the download button in the pdf.js viewer. With this set to `false`, the `:prompt-open-download --pdfjs` command (bound to `<Ctrl-p>` by default) can be used in the download prompt.

**No effect in Ermine**: qutebrowser's own machinery, which Ermine does not have.

- Type: `Bool`
- Default: `false`
- Per-site (`[[pattern]]`, `:set -u`)

### content.persistent_storage

Allow websites to request persistent storage quota via `navigator.webkitPersistentStorage.requestQuota`.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `BoolAsk`
- Default: `"ask"`
- Per-site (`[[pattern]]`, `:set -u`)

### content.plugins

Enable plugins in Web pages.

**No effect in Ermine**: Chromium no longer has the feature.

- Type: `Bool`
- Default: `false`
- Per-site (`[[pattern]]`, `:set -u`)

### content.print_element_backgrounds

Draw the background color and images also when the page is printed.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Bool`
- Default: `true`
- Per-site (`[[pattern]]`, `:set -u`)

### content.private_browsing

Open new windows in private browsing mode which does not record visited pages.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Bool`
- Default: `false`

### content.proxy

Proxy to use. In addition to the listed values, you can use a `socks://...` or `http://...` URL. Note that with QtWebEngine, it will take a couple of seconds until the change is applied, if this value is changed at runtime. Authentication for SOCKS proxies isn't supported due to Chromium limitations.

- Type: `Proxy`
- Default: `"system"`

### content.proxy_dns_requests

Send DNS requests over the configured proxy.

**No effect in Ermine**: Qt only: Ermine runs Chromium through CEF, not QtWebEngine.

- Type: `Bool`
- Default: `true`

### content.register_protocol_handler

Allow websites to register protocol handlers via `navigator.registerProtocolHandler`.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `BoolAsk`
- Default: `"ask"`
- Per-site (`[[pattern]]`, `:set -u`)

### content.tls.certificate_errors

How to proceed on TLS certificate errors.

- Type: `String`
- Default: `"ask"`
- Values: `ask`, `ask-block-thirdparty`, `block`, `load-insecurely`
- Per-site (`[[pattern]]`, `:set -u`)

### content.user_stylesheets

List of user stylesheet filenames to use.

- Type: `ListOrValue of File`
- Default: `[]`
- May be `null`

### content.webgl

Enable WebGL.

- Type: `Bool`
- Default: `true`
- Per-site (`[[pattern]]`, `:set -u`); applies in new tabs

### content.webrtc_ip_handling_policy

Which interfaces to expose via WebRTC.

- Type: `String`
- Default: `"all-interfaces"`
- Values: `all-interfaces`, `default-public-and-private-interfaces`, `default-public-interface-only`, `disable-non-proxied-udp`
- Needs a restart

### content.xss_auditing

Monitor load requests for cross-site scripting attempts. Suspicious scripts will be blocked and reported in the devtools JavaScript console. Note that bypasses for the XSS auditor are widely known and it can be abused for cross-site info leaks in some scenarios, see: https://www.chromium.org/developers/design-documents/xss-auditor

**No effect in Ermine**: Chromium no longer has the feature.

- Type: `Bool`
- Default: `false`
- Per-site (`[[pattern]]`, `:set -u`)

### content.mute

Automatically mute tabs. Note that if the `:tab-mute` command is used, the mute status for the affected tab is now controlled manually, and this setting doesn't have any effect.

- Type: `Bool`
- Default: `false`
- Per-site (`[[pattern]]`, `:set -u`); applies in new tabs

### content.javascript.jit

**Ermine** · Compile JavaScript with V8's JIT compilers. `false` runs a site's scripts in V8's interpreter only (Chromium's per-site JIT setting, the renderer gets `--jitless`): compute-heavy scripts run many times slower and WebAssembly is unavailable, but the compilers behind most browser exploits are out of reach. Takes URL patterns, so the JIT can be off by default and on for chosen sites. A change applies to pages loaded after it (`:reload` applies it to an open page).

- Type: `Bool`
- Default: `true`
- Per-site (`[[pattern]]`, `:set -u`)

### content.tracking_params

Query parameters taken out of a page's or frame's URL before the request goes out, as Brave's query filter does: the click ids that ad networks and mail campaigns add to links so the next site can tell where you came from (`fbclid`, `gclid`, `msclkid`, ...). The request is redirected to the URL without them; its other parameters, their order and the fragment stay as they were. A parameter goes only as `name=value` with a value. An entry ending in `*` names a prefix: add `utm_*` to drop the `utm_source`-style campaign tags too (not by default, since some sites read them). `[]` turns it off. Takes URL patterns, matched against the URL loaded; a pattern's list replaces the global one for those pages. Only GET navigations; scripts and images keep their URLs.

- Type: `List of String`
- Default: `["__hsfp", "__hssc", "__hstc", "__s", "_bhlid", "_branch_match_id", "_branch_referrer", "_gl", "_hsenc", "_openstat", "at_recipient_id", "at_recipient_list", "bbeml", "bsft_clkid", "bsft_uid", "dclid", "et_rid", "fb_action_ids", "fb_comment_id", "fbclid", "gclid", "guce_referrer", "guce_referrer_sig", "hsCtaTracking", "igsh", "igshid", "irclickid", "mc_eid", "ml_subscriber", "ml_subscriber_hash", "msclkid", "mtm_cid", "oft_c", "oft_ck", "oft_d", "oft_id", "oft_ids", "oft_k", "oft_lk", "oft_sk", "oly_anon_id", "oly_enc_id", "pk_cid", "rb_clickid", "s_cid", "sc_customer", "sc_eh", "sc_uid", "sfmc_activityid", "sfmc_id", "sms_click", "sms_source", "sms_uph", "srsltid", "ss_email_id", "syclid", "ttclid", "twclid", "unicorn_click_id", "vero_conv", "vero_id", "vgo_ee", "wbraid", "wickedid", "yclid", "ymclid", "ysclid"]`
- Per-site (`[[pattern]]`, `:set -u`)

### content.fingerprinting

Disguise what a page can read to tell this browser apart from others, as Brave's fingerprinting protection does. `standard`: what a page reads back from a canvas (`toDataURL`, `toBlob`, `getImageData`), from WebGL (`readPixels`) and from Web Audio (an `AudioBuffer`'s samples, an analyser's data) carries a little noise no one sees or hears, the GPU's model is left out of WebGL's renderer string, `navigator.hardwareConcurrency` and `navigator.deviceMemory` report a value at or below the real one, and `navigator.userAgentData.getHighEntropyValues` reports versions without their minor numbers. The noise is the same for one site (registrable domain) in all its tabs and frames, different for every other site and new at every start (and in every private tab), so sites cannot recognise you across sites or runs by it. `strict` also gives WebGL a generic vendor and renderer, reports the window's size as the screen's and the window at the screen's corner, removes `navigator.getBattery` and lists one media device per kind before a permission. `off` leaves pages alone. Takes URL patterns, matched against the page in the tab (its frames follow it) on scheme, host and port. Applies to pages loaded after a change. `ermine://security` shows the level of each open page.

- Type: `String`
- Default: `"standard"`
- Values: `standard`, `strict`, `off`
- Per-site (`[[pattern]]`, `:set -u`)

### content.https_upgrade

Load a page asked for as `http://` (typed, a link, a bookmark, a redirect) over `https://` first: Chromium's HTTPS-Upgrades. When that fails (no connection, a certificate or TLS error, no answer within 3 seconds) or the server sends it back to `http://`, the `http://` page loads, and that host stays on http until Ermine restarts. Never upgraded: `localhost` and loopback addresses, names without a public suffix (`*.local`, `*.internal`, `*.lan`, single-label intranet names), private, link-local and shared addresses, and URLs with a port other than 80. Only top-level navigations. Takes URL patterns, without paths: `false` for a site keeps it on http (a pattern cannot turn the upgrade on for a site while it is off globally).

- Type: `Bool`
- Default: `true`
- Per-site (`[[pattern]]`, `:set -u`)

### content.viewer.json

**Ermine** · Show JSON documents (`application/json`, `text/json`, `*+json`) pretty-printed: indented, coloured, objects and arrays collapsible, http(s) URLs as links. The page stays in its own origin and keeps its text: the Raw checkbox at the top shows it as served. Takes URL patterns. Documents over 5 MB stay raw. Applies to pages loaded after a change.

- Type: `Bool`
- Default: `true`
- Per-site (`[[pattern]]`, `:set -u`)

### content.viewer.markdown

**Ermine** · Show Markdown documents (`text/markdown`, `text/x-markdown`, and `text/plain` whose path ends in `.md` or `.markdown`, such as raw.githubusercontent.com and `file://` READMEs) rendered: headings, lists, tables, code. Raw HTML in the document is shown as text, and `javascript:`, `data:` and `file:` links as their text. The Raw checkbox at the top shows the text as served. Takes URL patterns. Documents over 1 MB stay raw. Applies to pages loaded after a change.

- Type: `Bool`
- Default: `true`
- Per-site (`[[pattern]]`, `:set -u`)

### content.retention.forget_after

Minutes after a site's last page closed before Ermine forgets the site: its cookies, its site storage (local storage, IndexedDB, Cache Storage, service workers and the rest of what a site stores) and its history rows. A site is one registrable domain (`mail.example.com` and `www.example.com` are `example.com`); it stays while a page of it is open in a tab that is not private, and its clock starts again when it closes again. Cookies of sites that never had a page of their own (third-party frames) go once they have not been read for as long. Hosts on `content.retention.keep` are never forgotten. At startup, and when the setting is turned on, sites not kept and not open whose last visit is older are forgotten at once. `0` (the default) forgets nothing: Ermine keeps every site's cookies, storage and history until they expire or you forget them; with a value set, every site not on `content.retention.keep` (Google's sign-in among them) is signed out that long after its last tab closed. The HTTP cache is shared by all sites and stays. `ermine://retention` lists what is pending and what was forgotten; `:retention-forget` forgets now.

- Type: `Int`
- Default: `0`
- Minimum: 0

### content.retention.keep

Domains whose cookies, site storage and history `content.retention.forget_after` never forgets (only while it is set; it is off by default, and then nothing is forgotten and this list does nothing): `github.com` keeps github.com and every subdomain of it (`.github.com` and `*.github.com` mean the same), `gist.github.com` only that host and its subdomains. Keep the sign-in hosts of a corporate single sign-on (`microsoftonline.com`, `office.com`, the identity provider, the company's domains), or every wipe signs you out; for Google, `google.com` and `youtube.com`.

- Type: `List of String`
- Default: `[]`

### content.safety.lists

Block lists of known phishing and malware sites: a page whose host or URL is listed is stopped before it loads and the warning page (`ermine://warning`) says which list named it; frames, scripts and images from a listed host are cancelled silently. The defaults are malware-filter's phishing list (OpenPhish, PhishTank) and its list of the URLhaus malware URLs that are online. Lists in adblock syntax (`||host^`, `||host/path^`), hosts files and plain host or URL lists are read; wildcard rules are skipped. `:adblock-update` downloads them (with the ad block lists), and so does a start whose lists are more than a day old; they are kept in `safety-lists.dat` in the Ermine home directory. `[]` turns the check off. `ermine://security` shows each list's entries and age.

- Type: `List of Url`
- Default: `["https://malware-filter.gitlab.io/malware-filter/phishing-filter.txt", "https://malware-filter.gitlab.io/malware-filter/urlhaus-filter-online.txt"]`

### content.safety.lookalike

Warn before loading a site whose domain imitates another: letters that pass for others (`rnicrosoft.com`, `g00gle.com`, a Cyrillic `а` in `pаypal.com`), a name that mixes alphabets, or one letter away from a name of six letters or more (`micosoft.com`). The names compared with are about 150 commonly impersonated domains (Microsoft, Google, Apple, Amazon, PayPal, GitHub, banks, Okta, DocuSign, Dropbox, social networks), the sites you visited five times or more, and `content.retention.keep`. A domain you visited before, one in `content.safety.allow` and the same name on another ending (`google.de`) are never warned about. Takes URL patterns, matched against the URL loaded.

- Type: `Bool`
- Default: `true`
- Per-site (`[[pattern]]`, `:set -u`)

### content.safety.signin

Warn when a page dressed as Microsoft's sign-in (two of: its sign-in form, files from Microsoft's sign-in servers, its logo, its "Sign in to your account" title, one of them the form or the files) is on a host that is not Microsoft's, before you type into it. Microsoft's sign-in hosts (`login.microsoftonline.com`, `login.live.com`, `*.b2clogin.com`, ...), Microsoft's own domains, Okta and ADFS (`/adfs/` paths) and `content.safety.signin_hosts` are never warned about. Takes URL patterns, matched against the page in the tab.

- Type: `Bool`
- Default: `true`
- Per-site (`[[pattern]]`, `:set -u`)

### content.safety.signin_hosts

Your organisation's own sign-in hosts, which may look like Microsoft's sign-in page and are not warned about by `content.safety.signin`: a custom domain of Entra External ID or Azure AD B2C, an ADFS or Okta host on a company domain. Each entry is a domain with its subdomains (`login.contoso.com`, `contoso.com`). Block lists never stop them either.

- Type: `List of String`
- Default: `[]`

### content.safety.clipboard

Guard the clipboard against pages: a page may copy only while you are interacting with it (a click or a key, Chromium's user activation), and a copy whose text is a command for the Run box or a terminal (`powershell`, `mshta`, `cmd /c`, a download piped into a shell, a command ending in an "I am not a robot" comment) is taken back and the page replaced by the warning page; this is how "paste this to verify you are human" (ClickFix) attacks start. Ordinary copy buttons (a URL, a code snippet) keep working. Takes URL patterns, matched against the page in the tab.

- Type: `Bool`
- Default: `true`
- Per-site (`[[pattern]]`, `:set -u`)

### content.safety.allow

Hosts no phishing or malware warning stops: not the block lists, not the look-alike, sign-in or clipboard checks. Each entry is a domain with its subdomains. The warning page's "Always allow this site" adds the page's host here (in `autoconfig.toml`).

- Type: `List of String`
- Default: `[]`

## completion

### completion.cmd_history_max_items

Number of commands to save in the command history. 0: no history / -1: up to 5000.

- Type: `Int`
- Default: `100`
- Minimum: -1

### completion.height

Height (in pixels or as percentage of the window) of the completion.

- Type: `PercOrInt`
- Default: `"50%"`

### completion.quick

Move on to the next part when there's only one possible completion left.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Bool`
- Default: `true`

### completion.show

When to show the autocompletion window.

- Type: `String`
- Default: `"always"`
- Values: `always`, `auto`, `never`

### completion.shrink

Shrink the completion to be smaller than the configured size if there are no scrollbars.

- Type: `Bool`
- Default: `false`

### completion.scrollbar.width

Width (in pixels) of the scrollbar in the completion window.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Int`
- Default: `12`
- Minimum: 0

### completion.scrollbar.padding

Padding (in pixels) of the scrollbar handle in the completion window.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Int`
- Default: `2`
- Minimum: 0

### completion.timestamp_format

Format of timestamps (e.g. for the history completion). See https://sqlite.org/lang_datefunc.html and https://docs.python.org/3/library/datetime.html#strftime-strptime-behavior for allowed substitutions.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `String`
- Default: `"%Y-%m-%d %H:%M"`
- May be `null`

### completion.web_history.exclude

A list of patterns which should not be shown in the history. This only affects the completion. Matching URLs are still saved in the history (and visible on the `:history` page), but hidden in the completion. Changing this setting will cause the completion history to be regenerated on the next start, which will take a short while.

- Type: `List of UrlPattern`
- Default: `[]`
- May be `null`; needs a restart

### completion.web_history.max_items

Number of URLs to show in the web history. 0: no history / -1: unlimited

- Type: `Int`
- Default: `-1`
- Minimum: -1

### completion.delay

Delay (in milliseconds) before updating completions after typing a character.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Int`
- Default: `0`
- Minimum: 0

### completion.min_chars

Minimum amount of characters needed to update completions.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Int`
- Default: `1`
- Minimum: 1

### completion.use_best_match

Execute the best-matching command on a partial match.

- Type: `Bool`
- Default: `false`

### completion.open_categories

Which categories to show (in which order) in the :open completion.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `FlagList`
- Default: `["searchengines", "quickmarks", "bookmarks", "history", "filesystem"]`
- Values: `searchengines`, `quickmarks`, `bookmarks`, `history`, `filesystem`
- May be `null`

### completion.favorite_paths

Default filesystem autocomplete suggestions for :open. The elements of this list show up in the completion window under the Filesystem category when the command line contains `:open` but no argument.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `List of String`
- Default: `[]`
- May be `null`

## downloads

### downloads.location.directory

Directory to save downloads to. If unset, a sensible OS-specific default is used.

- Type: `Directory`
- Default: `null`
- May be `null`

### downloads.location.prompt

Prompt the user for the download location. If set to false, `downloads.location.directory` will be used.

- Type: `Bool`
- Default: `true`

### downloads.location.remember

Remember the last used download directory.

- Type: `Bool`
- Default: `true`

### downloads.location.suggestion

What to display in the download filename input.

- Type: `String`
- Default: `"path"`
- Values: `path`, `filename`, `both`

### downloads.open_dispatcher

Default program used to open downloads. If null, the default internal handler is used. Any `{}` in the string will be expanded to the filename, else the filename will be appended.

- Type: `String`
- Default: `null`
- May be `null`

### downloads.position

Where to show the downloaded files.

- Type: `VerticalPosition`
- Default: `"top"`
- Values: `top`, `bottom`

### downloads.prevent_mixed_content

Automatically abort insecure (HTTP) downloads originating from secure (HTTPS) pages. For per-domain settings, the relevant URL is the URL initiating the download, not the URL the download itself is coming from. It's not recommended to set this setting to false globally.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Bool`
- Default: `true`
- Per-site (`[[pattern]]`, `:set -u`)

### downloads.remove_finished

Duration (in milliseconds) to wait before removing finished downloads. If set to -1, a finished download stays in the list for a day; the list keeps at most 200 finished ones whatever the value.

- Type: `Int`
- Default: `-1`
- Minimum: -1

### downloads.bar.keep_finished

Milliseconds a finished download's row stays in the downloads bar before it leaves by itself; a failed or canceled row stays three times as long, to be noticed. The bar takes no room once its last row has gone. Only the row goes: the download stays in the list for the `download-*` commands (`downloads.remove_finished`). `0`: a row leaves as its download finishes; at most a day (`86400000`). Running downloads keep their rows until you hide the bar: `xd` (`download-bar-toggle`), Escape in normal mode or the bar's ✕; they go on in the background, the statusbar shows how many run, and the bar comes back for a new download or a failure.

- Type: `Int`
- Default: `4000`
- Minimum: 0

## editor

### editor.command

Editor (and arguments) to use for the `edit-*` commands. The following placeholders are defined:

- Type: `ShellCommand`
- Default: `["gvim", "-f", "{file}", "-c", "normal {line}G{column0}l"]`

### editor.encoding

Encoding to use for the editor.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Encoding`
- Default: `"utf-8"`

### editor.remove_file

Delete the temporary file upon closing the editor.

- Type: `Bool`
- Default: `true`

## fileselect

### fileselect.handler

Handler for selecting file(s) in forms. If `external`, then the commands specified by `fileselect.single_file.command`, `fileselect.multiple_files.command` and `fileselect.folder.command` are used to select one file, multiple files, and folders, respectively.

- Type: `String`
- Default: `"default"`
- Values: `default`, `external`

### fileselect.single_file.command

Command (and arguments) to use for selecting a single file in forms. The command should write the selected file path to the specified file or stdout. The following placeholders are defined: * `{}`: Filename of the file to be written to. If not contained in any argument, the   standard output of the command is read instead.

- Type: `ShellCommand`
- Default: `["xterm", "-e", "ranger", "--choosefile={}"]`

### fileselect.multiple_files.command

Command (and arguments) to use for selecting multiple files in forms. The command should write the selected file paths to the specified file or to stdout, separated by newlines. The following placeholders are defined: * `{}`: Filename of the file to be written to. If not contained in any argument, the   standard output of the command is read instead.

- Type: `ShellCommand`
- Default: `["xterm", "-e", "ranger", "--choosefiles={}"]`

### fileselect.folder.command

Command (and arguments) to use for selecting a single folder in forms. The command should write the selected folder path to the specified file or stdout. The following placeholders are defined: * `{}`: Filename of the file to be written to. If not contained in any argument, the   standard output of the command is read instead.

- Type: `ShellCommand`
- Default: `["xterm", "-e", "ranger", "--choosedir={}"]`

## hints

### hints.auto_follow

When a hint can be automatically followed without pressing Enter.

- Type: `String`
- Default: `"unique-match"`
- Values: `always`, `unique-match`, `full-match`, `never`

### hints.auto_follow_timeout

Duration (in milliseconds) to ignore normal-mode key bindings after a successful auto-follow.

- Type: `Int`
- Default: `0`

### hints.border

CSS border value for hints.

- Type: `String`
- Default: `"1px solid #E3BE23"`

### hints.padding

Padding (in pixels) for hints.

- Type: `Padding`
- Default: `{ bottom = 0, left = 3, right = 3, top = 0 }`

### hints.radius

Rounding radius (in pixels) for the edges of hints.

- Type: `Int`
- Default: `3`
- Minimum: 0

### hints.chars

Characters used for hint strings.

- Type: `UniqueCharString`
- Default: `"asdfghjkl"`

### hints.dictionary

Dictionary file to be used by the word hints.

- Type: `File`
- Default: `"/usr/share/dict/words"`

### hints.find_implementation

Which implementation to use to find elements to hint.

**No effect in Ermine**: qutebrowser's own machinery, which Ermine does not have.

- Type: `String`
- Default: `"python"`
- Values: `javascript`, `python`

### hints.hide_unmatched_rapid_hints

Hide unmatched hints in rapid mode.

- Type: `Bool`
- Default: `true`

### hints.min_chars

Minimum number of characters used for hint strings.

- Type: `Int`
- Default: `1`
- Minimum: 1

### hints.mode

Mode to use for hints.

- Type: `String`
- Default: `"letter"`
- Values: `number`, `letter`, `word`

### hints.next_regexes

Comma-separated list of regular expressions to use for 'next' links.

- Type: `List of Regex`
- Default: `['\bnext\b', '\bmore\b', '\bnewer\b', '\b[>→≫]\b', '\b(>>|»)\b', '\bcontinue\b']`

### hints.prev_regexes

Comma-separated list of regular expressions to use for 'prev' links.

- Type: `List of Regex`
- Default: `['\bprev(ious)?\b', '\bback\b', '\bolder\b', '\b[<←≪]\b', '\b(<<|«)\b']`

### hints.scatter

Scatter hint key chains (like Vimium) or not (like dwb). Ignored for number hints.

- Type: `Bool`
- Default: `true`

### hints.selectors

CSS selectors used to determine which elements on a page should have hints.

- Type: `Dict of List`
- Default: `{ all = ["a", "area", "textarea", "select", 'input:not([type="hidden"])', "button", "frame", "iframe", "img", "link", "summary", '[contenteditable]:not([contenteditable="false"])', "[onclick]", "[onmousedown]", '[role="link"]', '[role="option"]', '[role="button"]', '[role="tab"]', '[role="checkbox"]', '[role="switch"]', '[role="menuitem"]', '[role="menuitemcheckbox"]', '[role="menuitemradio"]', '[role="treeitem"]', "[aria-haspopup]", "[ng-click]", "[ngClick]", "[data-ng-click]", "[x-ng-click]", '[tabindex]:not([tabindex="-1"])'], images = ["img"], inputs = ['input[type="text"]', 'input[type="date"]', 'input[type="datetime-local"]', 'input[type="email"]', 'input[type="month"]', 'input[type="number"]', 'input[type="password"]', 'input[type="search"]', 'input[type="tel"]', 'input[type="time"]', 'input[type="url"]', 'input[type="week"]', "input:not([type])", '[contenteditable]:not([contenteditable="false"])', "textarea"], links = ["a[href]", "area[href]", "link[href]", '[role="link"][href]'], media = ["audio", "img", "video"], url = ["[src]", "[href]"] }`
- Per-site (`[[pattern]]`, `:set -u`)

### hints.uppercase

Make characters in hint strings uppercase.

- Type: `Bool`
- Default: `false`

### hints.leave_on_load

Leave hint mode when starting a new page load.

- Type: `Bool`
- Default: `false`

## input

### input.escape_quits_reporter

Allow Escape to quit the crash reporter.

**No effect in Ermine**: qutebrowser's own machinery, which Ermine does not have.

- Type: `Bool`
- Default: `true`

### input.forward_unbound_keys

Which unbound keys to forward to the webview in normal mode.

- Type: `String`
- Default: `"auto"`
- Values: `all`, `auto`, `none`

### input.insert_mode.auto_load

Automatically enter insert mode if an editable element is focused after loading the page.

- Type: `Bool`
- Default: `false`

### input.insert_mode.auto_enter

Enter insert mode if an editable element is clicked.

- Type: `Bool`
- Default: `true`

### input.insert_mode.auto_leave

Leave insert mode if a non-editable element is clicked.

- Type: `Bool`
- Default: `true`

### input.insert_mode.plugins

Switch to insert mode when clicking flash and other plugins.

**No effect in Ermine**: Chromium no longer has the feature.

- Type: `Bool`
- Default: `false`

### input.insert_mode.leave_on_load

Leave insert mode when starting a new page load. Patterns may be unreliable on this setting, and they may match the url you are navigating to, or the URL you are navigating from.

- Type: `Bool`
- Default: `true`
- Per-site (`[[pattern]]`, `:set -u`)

### input.links_included_in_focus_chain

Include hyperlinks in the keyboard focus chain when tabbing.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Bool`
- Default: `true`
- Per-site (`[[pattern]]`, `:set -u`)

### input.mouse.back_forward_buttons

Enable back and forward buttons on the mouse.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Bool`
- Default: `true`

### input.mouse.rocker_gestures

Enable Opera-like mouse rocker gestures. This disables the context menu.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Bool`
- Default: `false`

### input.partial_timeout

Timeout (in milliseconds) for partially typed key bindings. If the current input forms only partial matches, the keystring will be cleared after this time. If set to 0, partially typed bindings are never cleared.

- Type: `Int`
- Default: `0`
- Minimum: 0

### input.spatial_navigation

Enable spatial navigation. Spatial navigation consists in the ability to navigate between focusable elements, such as hyperlinks and form controls, on a web page by using the Left, Right, Up and Down arrow keys. For example, if a user presses the Right key, heuristics determine whether there is an element they might be trying to reach towards the right and which element they probably want.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Bool`
- Default: `false`
- Per-site (`[[pattern]]`, `:set -u`)

### input.media_keys

Whether the underlying Chromium should handle media keys. On Linux, disabling this also disables Chromium's MPRIS integration.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Bool`
- Default: `true`
- Needs a restart

### input.match_counts

Interpret number prefixes as counts for bindings. This enables for vi-like bindings that can be prefixed with a number to indicate a count. Disabling it allows for emacs-like bindings where number keys are passed through (according to `input.forward_unbound_keys`) instead.

- Type: `Bool`
- Default: `true`

### input.mode_override

Mode to change to when focusing on a tab/URL changes.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `String`
- Default: `null`
- Values: `normal`, `insert`, `passthrough`
- May be `null`; per-site (`[[pattern]]`, `:set -u`)

## keyhint

### keyhint.blacklist

Keychains that shouldn't be shown in the keyhint dialog. Globs are supported, so `;*` will blacklist all keychains starting with `;`. Use `*` to disable keyhints.

- Type: `List of String`
- Default: `[]`
- May be `null`

### keyhint.radius

Rounding radius (in pixels) for the edges of the keyhint dialog.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Int`
- Default: `6`
- Minimum: 0

### keyhint.delay

Time (in milliseconds) from pressing a key to seeing the keyhint dialog.

- Type: `Int`
- Default: `500`
- Minimum: 0

## messages

### messages.timeout

Duration (in milliseconds) to show messages in the statusbar for. Set to 0 to never clear messages.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Int`
- Default: `3000`
- Minimum: 0

## prompt

### prompt.filebrowser

Show a filebrowser in download prompts.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Bool`
- Default: `true`

### prompt.radius

Rounding radius (in pixels) for the edges of prompts.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Int`
- Default: `8`
- Minimum: 0

## scrolling

### scrolling.bar

When/how to show the scrollbar.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `String`
- Default: `"overlay"`
- Values: `always`, `never`, `when-searching`, `overlay`

### scrolling.smooth

Enable smooth scrolling for web pages. Note smooth scrolling does not work with the `:scroll-px` command.

- Type: `Bool`
- Default: `true`
- Per-site (`[[pattern]]`, `:set -u`); needs a restart

## spellcheck

### spellcheck.languages

Languages to use for spell checking, as Chromium's dictionaries. Empty: the languages of `content.headers.accept_language` that name a region (`en-US`), else the locale's. macOS checks with the system spell checker, which detects the language itself; Linux uses a Hunspell dictionary per language, which Chromium downloads into the profile.

- Type: `List of String`
- Default: `[]`
- Values: `af-ZA`, `bg-BG`, `ca-ES`, `cs-CZ`, `da-DK`, `de-DE`, `el-GR`, `en-AU`, `en-CA`, `en-GB`, `en-US`, `es-ES`, `et-EE`, `fa-IR`, `fo-FO`, `fr-FR`, `he-IL`, `hi-IN`, `hr-HR`, `hu-HU`, `id-ID`, `it-IT`, `ko`, `lt-LT`, `lv-LV`, `nb-NO`, `nl-NL`, `pl-PL`, `pt-BR`, `pt-PT`, `ro-RO`, `ru-RU`, `sh`, `sk-SK`, `sl-SI`, `sq`, `sr`, `sv-SE`, `ta-IN`, `tg-TG`, `tr-TR`, `uk-UA`, `vi-VN`
- May be `null`

## statusbar

### statusbar.show

When to show the statusbar.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `String`
- Default: `"always"`
- Values: `always`, `never`, `in-mode`

### statusbar.padding

Padding (in pixels) for the statusbar.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Padding`
- Default: `{ bottom = 1, left = 0, right = 0, top = 1 }`

### statusbar.position

Position of the status bar.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `VerticalPosition`
- Default: `"bottom"`
- Values: `top`, `bottom`

### statusbar.widgets

List of widgets displayed in the statusbar.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `List of StatusbarWidget`
- Default: `["keypress", "search_match", "url", "scroll", "history", "tabs", "progress"]`
- Values: `url`, `scroll`, `scroll_raw`, `history`, `search_match`, `tabs`, `keypress`, `progress`, `text:foo`, `clock`
- May be `null`

## tabs

### tabs.background

Open new tabs (middleclick/ctrl+click) in the background.

- Type: `Bool`
- Default: `true`

### tabs.close_mouse_button

Mouse button with which to close tabs.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `String`
- Default: `"middle"`
- Values: `right`, `middle`, `none`

### tabs.close_mouse_button_on_bar

How to behave when the close mouse button is pressed on the tab bar.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `String`
- Default: `"new-tab"`
- Values: `new-tab`, `close-current`, `close-last`, `ignore`

### tabs.favicons.scale

Scaling factor for favicons in the tab bar. The tab size is unchanged, so big favicons also require extra `tabs.padding`.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Float`
- Default: `1.0`
- Minimum: 0

### tabs.favicons.show

When to show favicons in the tab bar. When switching this from never to always/pinned, note that favicons might not be loaded yet, thus tabs might require a reload to display them.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `String`
- Default: `"always"`
- Values: `always`, `never`, `pinned`

### tabs.last_close

How to behave when the last tab is closed. If the `tabs.tabs_are_windows` setting is set, this is ignored and the behavior is always identical to the `close` value.

- Type: `String`
- Default: `"ignore"`
- Values: `ignore`, `blank`, `startpage`, `default-page`, `close`

### tabs.mousewheel_switching

Switch between tabs using the mouse wheel.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Bool`
- Default: `true`

### tabs.new_position.related

Position of new tabs opened from another tab. See `tabs.new_position.stacking` for controlling stacking behavior.

- Type: `NewTabPosition`
- Default: `"next"`
- Values: `prev`, `next`, `first`, `last`

### tabs.new_position.unrelated

Position of new tabs which are not opened from another tab. See `tabs.new_position.stacking` for controlling stacking behavior.

- Type: `NewTabPosition`
- Default: `"last"`
- Values: `prev`, `next`, `first`, `last`

### tabs.new_position.stacking

Stack related tabs on top of each other when opened consecutively. Only applies for `next` and `prev` values of `tabs.new_position.related` and `tabs.new_position.unrelated`.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Bool`
- Default: `true`

### tabs.padding

Padding (in pixels) around text for tabs.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Padding`
- Default: `{ bottom = 0, left = 5, right = 5, top = 0 }`

### tabs.mode_on_change

When switching tabs, what input mode is applied.

- Type: `String`
- Default: `"normal"`
- Values: `persist`, `restore`, `normal`

### tabs.position

Position of the tab bar.

- Type: `Position`
- Default: `"top"`
- Values: `top`, `bottom`, `left`, `right`
- Refused in Ermine: `left` (vertical tab bars (left, right) are not supported; use top or bottom)
- Refused in Ermine: `right` (vertical tab bars (left, right) are not supported; use top or bottom)

### tabs.select_on_remove

Which tab to select when the focused tab is removed.

- Type: `SelectOnRemove`
- Default: `"next"`
- Values: `prev`, `next`, `last-used`

### tabs.show

When to show the tab bar.

- Type: `String`
- Default: `"always"`
- Values: `always`, `never`, `multiple`, `switching`

### tabs.show_switching_delay

Duration (in milliseconds) to show the tab bar before hiding it when tabs.show is set to 'switching'.

- Type: `Int`
- Default: `800`
- Minimum: 0

### tabs.tabs_are_windows

Open a new window for every tab.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Bool`
- Default: `false`

### tabs.title.alignment

Alignment of the text inside of tabs.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `TextAlignment`
- Default: `"left"`
- Values: `left`, `right`, `center`

### tabs.title.elide

Position of ellipsis in truncated title of tabs.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `ElidePosition`
- Default: `"right"`
- Values: `left`, `right`, `middle`, `none`

### tabs.title.format

Format to use for the tab title. The following placeholders are defined:

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `FormatString`
- Default: `"{audio}{index}: {current_title}"`
- May be `null`

### tabs.title.format_pinned

Format to use for the tab title for pinned tabs. The same placeholders like for `tabs.title.format` are defined.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `FormatString`
- Default: `"{index}"`
- May be `null`

### tabs.width

Width (in pixels or as percentage of the window) of the tab bar if it's vertical.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `PercOrInt`
- Default: `"15%"`

### tabs.min_width

Minimum width (in pixels) of tabs (-1 for the default minimum size behavior). This setting only applies when tabs are horizontal. This setting does not apply to pinned tabs, unless `tabs.pinned.shrink` is False.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Int`
- Default: `-1`
- Minimum: -1

### tabs.max_width

Maximum width (in pixels) of tabs (-1 for no maximum). This setting only applies when tabs are horizontal. This setting does not apply to pinned tabs, unless `tabs.pinned.shrink` is False. This setting may not apply properly if max_width is smaller than the minimum size of tab contents, or smaller than tabs.min_width.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Int`
- Default: `-1`
- Minimum: -1

### tabs.indicator.width

Width (in pixels) of the progress indicator (0 to disable).

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Int`
- Default: `3`
- Minimum: 0

### tabs.indicator.padding

Padding (in pixels) for tab indicators.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Padding`
- Default: `{ bottom = 2, left = 0, right = 4, top = 2 }`

### tabs.pinned.shrink

Shrink pinned tabs down to their contents.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Bool`
- Default: `true`

### tabs.pinned.frozen

Force pinned tabs to stay at fixed URL.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Bool`
- Default: `true`

### tabs.undo_stack_size

Number of closed tabs (per window) and closed windows to remember for :undo (-1: up to 1000). A closed tab not restored within a day is forgotten.

- Type: `Int`
- Default: `100`
- Minimum: -1

### tabs.wrap

Wrap when changing tabs.

- Type: `Bool`
- Default: `true`

### tabs.focus_stack_size

Maximum stack size to remember for tab switches (-1 for no maximum).

- Type: `Int`
- Default: `10`
- Minimum: -1

### tabs.tooltips

Show tooltips on tabs. Note this setting only affects windows opened after it has been set.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Bool`
- Default: `true`

### tabs.discard.after

**Ermine** · Minutes a background pane may go unused before Ermine discards it to give its memory back: its web view and renderer process close, it keeps its place, title and name in the tab bar (dimmed) and `ermine://tabs`, and showing it again reloads its URL. Under memory pressure the least recently used background pane goes at once. Never discarded: the panes of a window's current tab, pinned tabs, private tabs, pages using the camera, microphone or screen, playing media or holding form edits, downloading, or with DevTools open. `0` never discards (also under pressure); takes URL patterns, so `0` for a site exempts it. Back/forward history does not survive a discard.

- Type: `Int`
- Default: `30`
- Minimum: 0
- Per-site (`[[pattern]]`, `:set -u`)

## url

### url.auto_search

What search to start when something else than a URL is entered.

- Type: `String`
- Default: `"naive"`
- Values: `naive`, `dns`, `never`, `schemeless`

### url.default_page

Page to open if :open -t/-b/-w is used without URL. Use `about:blank` for a blank page.

- Type: `FuzzyUrl`
- Default: `"ermine://start"`

### url.incdec_segments

URL segments where `:navigate increment/decrement` will search for a number.

- Type: `FlagList`
- Default: `["path", "query"]`
- Values: `host`, `port`, `path`, `query`, `anchor`

### url.open_base_url

Open base URL of the searchengine if a searchengine shortcut is invoked without parameters.

- Type: `Bool`
- Default: `false`

### url.searchengines

Search engines which can be used via the address bar.

- Type: `Dict of SearchEngineUrl`
- Default: `{ DEFAULT = "https://duckduckgo.com/?q={}" }`

### url.start_pages

Page(s) to open at the start.

- Type: `ListOrValue of FuzzyUrl`
- Default: `["ermine://start"]`

### url.yank_ignored_parameters

URL parameters to strip when yanking a URL.

- Type: `List of String`
- Default: `["ref", "utm_source", "utm_medium", "utm_campaign", "utm_term", "utm_content", "utm_name"]`
- May be `null`

## window

### window.hide_decoration

Hide the window decoration.

- Type: `Bool`
- Default: `false`

### window.title_format

Format to use for the window title. The same placeholders like for `tabs.title.format` are defined.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `FormatString`
- Default: `"{perc}{current_title}{title_sep}qutebrowser"`

### window.transparent

Set the main window background to transparent.

**No effect in Ermine**: Qt only: Ermine runs Chromium through CEF, not QtWebEngine.

- Type: `Bool`
- Default: `false`

### window.fullscreen

Open every window fullscreen: the first one at startup and new ones (`:open -w`, a restored session). On macOS that is the system's full-screen mode, the window in its own Space. `:fullscreen` still toggles it; Escape does not leave it (`fullscreen --leave` leaves only fullscreen a page asked for). Applies to windows opened after a change.

- Type: `Bool`
- Default: `false`

### window.single

Keep Ermine to one window: whatever would open another opens as a tab of it instead. That is `:open -w` and the other `-w`/`--window` flags (`tab-clone`, `undo`, `back`, `forward`, `navigate`, `help`, `bookmark-load`, `quickmark-load`), `new_instance_open_target = window` and `private-window` (a private tab), RPC `tab.open` with `window: "new"`, and `:tab-give` without a window id (the tab stays where it is). A session saved with several windows is restored into the one window: its active window's tabs first, then each other window's tabs in their saved order, none dropped; saved again, it is a one-window session. On by default since 3.0.0; with it off `-w` opens windows again. Windows that are open when the setting is turned on stay until they are closed.

- Type: `Bool`
- Default: `true`

## zoom

### zoom.default

Default zoom level.

- Type: `Perc`
- Default: `"100%"`

### zoom.levels

Available zoom levels.

- Type: `List of Perc`
- Default: `["25%", "33%", "50%", "67%", "75%", "90%", "100%", "110%", "125%", "150%", "175%", "200%", "250%", "300%", "400%", "500%"]`
- Minimum: 0

### zoom.mouse_divider

Number of zoom increments to divide the mouse wheel movements to.

**No effect in Ermine**: not implemented in Ermine yet.

- Type: `Int`
- Default: `512`
- Minimum: 0

### zoom.text_only

Apply the zoom factor on a frame only to the text or to all content.

**No effect in Ermine**: QtWebKit only.

- Type: `Bool`
- Default: `false`
- Per-site (`[[pattern]]`, `:set -u`)

## colors

### colors.completion.fg

Text color of the completion widget. May be a single color to use for all columns or a list of three colors, one for each column.

- Type: `ListOrValue of QtColor`
- Default: `["white", "white", "white"]`

### colors.completion.odd.bg

Background color of the completion widget for odd rows.

- Type: `QssColor`
- Default: `"#444444"`

### colors.completion.even.bg

Background color of the completion widget for even rows.

- Type: `QssColor`
- Default: `"#333333"`

### colors.completion.category.fg

Foreground color of completion widget category headers.

- Type: `QtColor`
- Default: `"white"`

### colors.completion.category.bg

Background color of the completion widget category headers.

- Type: `QssColor`
- Default: `"qlineargradient(x1:0, y1:0, x2:0, y2:1, stop:0 #888888, stop:1 #505050)"`

### colors.completion.category.border.top

Top border color of the completion widget category headers.

- Type: `QssColor`
- Default: `"black"`

### colors.completion.category.border.bottom

Bottom border color of the completion widget category headers.

- Type: `QssColor`
- Default: `"black"`

### colors.completion.item.selected.fg

Foreground color of the selected completion item.

- Type: `QtColor`
- Default: `"black"`

### colors.completion.item.selected.bg

Background color of the selected completion item.

- Type: `QssColor`
- Default: `"#e8c000"`

### colors.completion.item.selected.border.top

Top border color of the selected completion item.

- Type: `QssColor`
- Default: `"#bbbb00"`

### colors.completion.item.selected.border.bottom

Bottom border color of the selected completion item.

- Type: `QssColor`
- Default: `"#bbbb00"`

### colors.completion.item.selected.match.fg

Foreground color of the matched text in the selected completion item.

**No effect in Ermine**: Ermine's chrome draws no such element (a tab's load indicator, the progress bar, the completion scrollbar and match highlighting, URL colours for a hovered link, an error or a warning, a prompt box).

- Type: `QtColor`
- Default: `"#ff4444"`

### colors.completion.match.fg

Foreground color of the matched text in the completion.

**No effect in Ermine**: Ermine's chrome draws no such element (a tab's load indicator, the progress bar, the completion scrollbar and match highlighting, URL colours for a hovered link, an error or a warning, a prompt box).

- Type: `QtColor`
- Default: `"#ff4444"`

### colors.completion.scrollbar.fg

Color of the scrollbar handle in the completion view.

**No effect in Ermine**: Ermine's chrome draws no such element (a tab's load indicator, the progress bar, the completion scrollbar and match highlighting, URL colours for a hovered link, an error or a warning, a prompt box).

- Type: `QssColor`
- Default: `"white"`

### colors.completion.scrollbar.bg

Color of the scrollbar in the completion view.

**No effect in Ermine**: Ermine's chrome draws no such element (a tab's load indicator, the progress bar, the completion scrollbar and match highlighting, URL colours for a hovered link, an error or a warning, a prompt box).

- Type: `QssColor`
- Default: `"#333333"`

### colors.tooltip.bg

Background color of tooltips. If set to null, the Qt default is used.

**No effect in Ermine**: Chromium draws tooltips and context menus in the system's colours.

- Type: `QssColor`
- Default: `null`
- May be `null`

### colors.tooltip.fg

Foreground color of tooltips. If set to null, the Qt default is used.

**No effect in Ermine**: Chromium draws tooltips and context menus in the system's colours.

- Type: `QssColor`
- Default: `null`
- May be `null`

### colors.contextmenu.menu.bg

Background color of the context menu. If set to null, the Qt default is used.

**No effect in Ermine**: Chromium draws tooltips and context menus in the system's colours.

- Type: `QssColor`
- Default: `null`
- May be `null`

### colors.contextmenu.menu.fg

Foreground color of the context menu. If set to null, the Qt default is used.

**No effect in Ermine**: Chromium draws tooltips and context menus in the system's colours.

- Type: `QssColor`
- Default: `null`
- May be `null`

### colors.contextmenu.selected.bg

Background color of the context menu's selected item. If set to null, the Qt default is used.

**No effect in Ermine**: Chromium draws tooltips and context menus in the system's colours.

- Type: `QssColor`
- Default: `null`
- May be `null`

### colors.contextmenu.selected.fg

Foreground color of the context menu's selected item. If set to null, the Qt default is used.

**No effect in Ermine**: Chromium draws tooltips and context menus in the system's colours.

- Type: `QssColor`
- Default: `null`
- May be `null`

### colors.contextmenu.disabled.bg

Background color of disabled items in the context menu. If set to null, the Qt default is used.

**No effect in Ermine**: Chromium draws tooltips and context menus in the system's colours.

- Type: `QssColor`
- Default: `null`
- May be `null`

### colors.contextmenu.disabled.fg

Foreground color of disabled items in the context menu. If set to null, the Qt default is used.

**No effect in Ermine**: Chromium draws tooltips and context menus in the system's colours.

- Type: `QssColor`
- Default: `null`
- May be `null`

### colors.downloads.bar.bg

Background color for the download bar.

- Type: `QssColor`
- Default: `"black"`

### colors.downloads.start.fg

Color gradient start for download text.

- Type: `QtColor`
- Default: `"white"`

### colors.downloads.start.bg

Color gradient start for download backgrounds.

- Type: `QtColor`
- Default: `"#0000aa"`

### colors.downloads.stop.fg

Color gradient end for download text.

- Type: `QtColor`
- Default: `"white"`

### colors.downloads.stop.bg

Color gradient stop for download backgrounds.

- Type: `QtColor`
- Default: `"#00aa00"`

### colors.downloads.system.fg

Color gradient interpolation system for download text.

- Type: `ColorSystem`
- Default: `"rgb"`
- Values: `rgb`, `hsv`, `hsl`, `none`

### colors.downloads.system.bg

Color gradient interpolation system for download backgrounds.

- Type: `ColorSystem`
- Default: `"rgb"`
- Values: `rgb`, `hsv`, `hsl`, `none`

### colors.downloads.error.fg

Foreground color for downloads with errors.

- Type: `QtColor`
- Default: `"white"`

### colors.downloads.error.bg

Background color for downloads with errors.

- Type: `QtColor`
- Default: `"red"`

### colors.hints.fg

Font color for hints.

- Type: `QssColor`
- Default: `"black"`

### colors.hints.bg

Background color for hints. Note that you can use a `rgba(...)` value for transparency.

- Type: `QssColor`
- Default: `"qlineargradient(x1:0, y1:0, x2:0, y2:1, stop:0 rgba(255, 247, 133, 0.8), stop:1 rgba(255, 197, 66, 0.8))"`

### colors.hints.match.fg

Font color for the matched part of hints.

- Type: `QtColor`
- Default: `"green"`

### colors.keyhint.fg

Text color for the keyhint widget.

- Type: `QssColor`
- Default: `"#FFFFFF"`

### colors.keyhint.suffix.fg

Highlight color for keys to complete the current keychain.

- Type: `QssColor`
- Default: `"#FFFF00"`

### colors.keyhint.bg

Background color of the keyhint widget.

- Type: `QssColor`
- Default: `"rgba(0, 0, 0, 80%)"`

### colors.messages.error.fg

Foreground color of an error message.

- Type: `QssColor`
- Default: `"white"`

### colors.messages.error.bg

Background color of an error message.

- Type: `QssColor`
- Default: `"red"`

### colors.messages.error.border

Border color of an error message.

- Type: `QssColor`
- Default: `"#bb0000"`

### colors.messages.warning.fg

Foreground color of a warning message.

- Type: `QssColor`
- Default: `"black"`

### colors.messages.warning.bg

Background color of a warning message.

- Type: `QssColor`
- Default: `"darkorange"`

### colors.messages.warning.border

Border color of a warning message.

- Type: `QssColor`
- Default: `"#d47300"`

### colors.messages.info.fg

Foreground color of an info message.

- Type: `QssColor`
- Default: `"white"`

### colors.messages.info.bg

Background color of an info message.

- Type: `QssColor`
- Default: `"black"`

### colors.messages.info.border

Border color of an info message.

- Type: `QssColor`
- Default: `"#333333"`

### colors.prompts.fg

Foreground color for prompts.

- Type: `QssColor`
- Default: `"white"`

### colors.prompts.border

Border used around UI elements in prompts.

**No effect in Ermine**: Ermine's chrome draws no such element (a tab's load indicator, the progress bar, the completion scrollbar and match highlighting, URL colours for a hovered link, an error or a warning, a prompt box).

- Type: `String`
- Default: `"1px solid gray"`

### colors.prompts.bg

Background color for prompts.

- Type: `QssColor`
- Default: `"#444444"`

### colors.prompts.selected.fg

Foreground color for the selected item in filename prompts.

- Type: `QssColor`
- Default: `"white"`

### colors.prompts.selected.bg

Background color for the selected item in filename prompts.

- Type: `QssColor`
- Default: `"grey"`

### colors.statusbar.normal.fg

Foreground color of the statusbar.

- Type: `QssColor`
- Default: `"white"`

### colors.statusbar.normal.bg

Background color of the statusbar.

- Type: `QssColor`
- Default: `"black"`

### colors.statusbar.insert.fg

Foreground color of the statusbar in insert mode.

- Type: `QssColor`
- Default: `"white"`

### colors.statusbar.insert.bg

Background color of the statusbar in insert mode.

- Type: `QssColor`
- Default: `"darkgreen"`

### colors.statusbar.passthrough.fg

Foreground color of the statusbar in passthrough mode.

- Type: `QssColor`
- Default: `"white"`

### colors.statusbar.passthrough.bg

Background color of the statusbar in passthrough mode.

- Type: `QssColor`
- Default: `"darkblue"`

### colors.statusbar.private.fg

Foreground color of the statusbar in private browsing mode.

- Type: `QssColor`
- Default: `"white"`

### colors.statusbar.private.bg

Background color of the statusbar in private browsing mode.

- Type: `QssColor`
- Default: `"#666666"`

### colors.statusbar.command.fg

Foreground color of the statusbar in command mode.

- Type: `QssColor`
- Default: `"white"`

### colors.statusbar.command.bg

Background color of the statusbar in command mode.

- Type: `QssColor`
- Default: `"black"`

### colors.statusbar.command.private.fg

Foreground color of the statusbar in private browsing + command mode.

- Type: `QssColor`
- Default: `"white"`

### colors.statusbar.command.private.bg

Background color of the statusbar in private browsing + command mode.

- Type: `QssColor`
- Default: `"darkslategray"`

### colors.statusbar.caret.fg

Foreground color of the statusbar in caret mode.

- Type: `QssColor`
- Default: `"white"`

### colors.statusbar.caret.bg

Background color of the statusbar in caret mode.

- Type: `QssColor`
- Default: `"purple"`

### colors.statusbar.caret.selection.fg

Foreground color of the statusbar in caret mode with a selection.

- Type: `QssColor`
- Default: `"white"`

### colors.statusbar.caret.selection.bg

Background color of the statusbar in caret mode with a selection.

- Type: `QssColor`
- Default: `"#a12dff"`

### colors.statusbar.progress.bg

Background color of the progress bar.

**No effect in Ermine**: Ermine's chrome draws no such element (a tab's load indicator, the progress bar, the completion scrollbar and match highlighting, URL colours for a hovered link, an error or a warning, a prompt box).

- Type: `QssColor`
- Default: `"white"`

### colors.statusbar.url.fg

Default foreground color of the URL in the statusbar.

- Type: `QssColor`
- Default: `"white"`

### colors.statusbar.url.error.fg

Foreground color of the URL in the statusbar on error.

**No effect in Ermine**: Ermine's chrome draws no such element (a tab's load indicator, the progress bar, the completion scrollbar and match highlighting, URL colours for a hovered link, an error or a warning, a prompt box).

- Type: `QssColor`
- Default: `"orange"`

### colors.statusbar.url.hover.fg

Foreground color of the URL in the statusbar for hovered links.

**No effect in Ermine**: Ermine's chrome draws no such element (a tab's load indicator, the progress bar, the completion scrollbar and match highlighting, URL colours for a hovered link, an error or a warning, a prompt box).

- Type: `QssColor`
- Default: `"aqua"`

### colors.statusbar.url.success.http.fg

Foreground color of the URL in the statusbar on successful load (http).

- Type: `QssColor`
- Default: `"white"`

### colors.statusbar.url.success.https.fg

Foreground color of the URL in the statusbar on successful load (https).

- Type: `QssColor`
- Default: `"lime"`

### colors.statusbar.url.warn.fg

Foreground color of the URL in the statusbar when there's a warning.

**No effect in Ermine**: Ermine's chrome draws no such element (a tab's load indicator, the progress bar, the completion scrollbar and match highlighting, URL colours for a hovered link, an error or a warning, a prompt box).

- Type: `QssColor`
- Default: `"yellow"`

### colors.tabs.bar.bg

Background color of the tab bar.

- Type: `QssColor`
- Default: `"#555555"`

### colors.tabs.indicator.start

Color gradient start for the tab indicator.

**No effect in Ermine**: Ermine's chrome draws no such element (a tab's load indicator, the progress bar, the completion scrollbar and match highlighting, URL colours for a hovered link, an error or a warning, a prompt box).

- Type: `QtColor`
- Default: `"#0000aa"`

### colors.tabs.indicator.stop

Color gradient end for the tab indicator.

**No effect in Ermine**: Ermine's chrome draws no such element (a tab's load indicator, the progress bar, the completion scrollbar and match highlighting, URL colours for a hovered link, an error or a warning, a prompt box).

- Type: `QtColor`
- Default: `"#00aa00"`

### colors.tabs.indicator.error

Color for the tab indicator on errors.

**No effect in Ermine**: Ermine's chrome draws no such element (a tab's load indicator, the progress bar, the completion scrollbar and match highlighting, URL colours for a hovered link, an error or a warning, a prompt box).

- Type: `QtColor`
- Default: `"#ff0000"`

### colors.tabs.indicator.system

Color gradient interpolation system for the tab indicator.

**No effect in Ermine**: Ermine's chrome draws no such element (a tab's load indicator, the progress bar, the completion scrollbar and match highlighting, URL colours for a hovered link, an error or a warning, a prompt box).

- Type: `ColorSystem`
- Default: `"rgb"`
- Values: `rgb`, `hsv`, `hsl`, `none`

### colors.tabs.odd.fg

Foreground color of unselected odd tabs.

- Type: `QtColor`
- Default: `"white"`

### colors.tabs.odd.bg

Background color of unselected odd tabs.

- Type: `QtColor`
- Default: `"grey"`

### colors.tabs.even.fg

Foreground color of unselected even tabs.

- Type: `QtColor`
- Default: `"white"`

### colors.tabs.even.bg

Background color of unselected even tabs.

- Type: `QtColor`
- Default: `"darkgrey"`

### colors.tabs.selected.odd.fg

Foreground color of selected odd tabs.

- Type: `QtColor`
- Default: `"white"`

### colors.tabs.selected.odd.bg

Background color of selected odd tabs.

- Type: `QtColor`
- Default: `"black"`

### colors.tabs.selected.even.fg

Foreground color of selected even tabs.

- Type: `QtColor`
- Default: `"white"`

### colors.tabs.selected.even.bg

Background color of selected even tabs.

- Type: `QtColor`
- Default: `"black"`

### colors.tabs.pinned.odd.fg

Foreground color of pinned unselected odd tabs.

- Type: `QtColor`
- Default: `"white"`

### colors.tabs.pinned.odd.bg

Background color of pinned unselected odd tabs.

- Type: `QtColor`
- Default: `"seagreen"`

### colors.tabs.pinned.even.fg

Foreground color of pinned unselected even tabs.

- Type: `QtColor`
- Default: `"white"`

### colors.tabs.pinned.even.bg

Background color of pinned unselected even tabs.

- Type: `QtColor`
- Default: `"darkseagreen"`

### colors.tabs.pinned.selected.odd.fg

Foreground color of pinned selected odd tabs.

- Type: `QtColor`
- Default: `"white"`

### colors.tabs.pinned.selected.odd.bg

Background color of pinned selected odd tabs.

- Type: `QtColor`
- Default: `"black"`

### colors.tabs.pinned.selected.even.fg

Foreground color of pinned selected even tabs.

- Type: `QtColor`
- Default: `"white"`

### colors.tabs.pinned.selected.even.bg

Background color of pinned selected even tabs.

- Type: `QtColor`
- Default: `"black"`

### colors.webpage.bg

Background color for webpages if unset (or empty to use the theme's color).

- Type: `QtColor`
- Default: `"white"`
- May be `null`; applies in new tabs

### colors.webpage.preferred_color_scheme

Value to use for `prefers-color-scheme:` for websites. The "light" value is only available with QtWebEngine 5.15.2+. On older versions, it is the same as "auto". The "auto" value is broken on QtWebEngine 5.15.2 due to a Qt bug. There, it will fall back to "light" unconditionally.

- Type: `String`
- Default: `"auto"`
- Values: `auto`, `light`, `dark`
- Needs a restart

### colors.webpage.darkmode.enabled

Render all web contents using a dark theme. On QtWebEngine &lt; 6.7, this setting requires a restart and does not support URL patterns, only the global setting is applied. Example configurations from Chromium's `chrome://flags`: - "With simple HSL/CIELAB/RGB-based inversion": Set   `colors.webpage.darkmode.algorithm` accordingly, and   set `colors.webpage.darkmode.policy.images` to `never`.

- Type: `Bool`
- Default: `false`
- Per-site (`[[pattern]]`, `:set -u`)

### colors.webpage.darkmode.algorithm

Which algorithm to use for modifying how colors are rendered with dark mode. The `lightness-cielab` value was added with QtWebEngine 5.14 and is treated like `lightness-hsl` with older QtWebEngine versions.

**No effect in Ermine**: Chromium's forced dark mode runs with its own defaults.

- Type: `String`
- Default: `"lightness-cielab"`
- Values: `lightness-cielab`, `lightness-hsl`, `brightness-rgb`
- Needs a restart

### colors.webpage.darkmode.contrast

Contrast for dark mode. This only has an effect when `colors.webpage.darkmode.algorithm` is set to `lightness-hsl` or `brightness-rgb`.

**No effect in Ermine**: Chromium's forced dark mode runs with its own defaults.

- Type: `Float`
- Default: `0.0`
- Range: -1 to 1
- Needs a restart

### colors.webpage.darkmode.policy.images

Which images to apply dark mode to.

**No effect in Ermine**: Chromium's forced dark mode runs with its own defaults.

- Type: `String`
- Default: `"smart"`
- Values: `always`, `never`, `smart`, `smart-simple`
- Needs a restart

### colors.webpage.darkmode.policy.page

Which pages to apply dark mode to. The underlying Chromium setting has been removed in QtWebEngine 5.15.3, thus this setting is ignored there. Instead, every element is now classified individually.

**No effect in Ermine**: Chromium's forced dark mode runs with its own defaults.

- Type: `String`
- Default: `"smart"`
- Values: `always`, `smart`
- Needs a restart

### colors.webpage.darkmode.threshold.foreground

Threshold for inverting text with dark mode. Text colors with brightness below this threshold will be inverted, and above it will be left as in the original, non-dark-mode page. Set to 256 to always invert text color or to 0 to never invert text color.

**No effect in Ermine**: Chromium's forced dark mode runs with its own defaults.

- Type: `Int`
- Default: `256`
- Range: 0 to 256
- Needs a restart

### colors.webpage.darkmode.threshold.background

Threshold for inverting background elements with dark mode. Background elements with brightness above this threshold will be inverted, and below it will be left as in the original, non-dark-mode page. Set to 256 to never invert the color or to 0 to always invert it. Note: This behavior is the opposite of `colors.webpage.darkmode.threshold.foreground`!

**No effect in Ermine**: Chromium's forced dark mode runs with its own defaults.

- Type: `Int`
- Default: `0`
- Range: 0 to 256
- Needs a restart

### colors.theme

The colour theme of the tab bar, status bar, completion, keyhint, prompts, messages and hint labels, and of the `ermine://` pages: `ermine` (the dark default), `light`, `catppuccin-mocha`, `catppuccin-latte`, `gruvbox-dark`, `gruvbox-light`, `nord` or `tokyo-night`. A theme paints only what you did not set: a `colors.*` value from config.toml, autoconfig.toml or `:set` wins over it. `ermine://themes` shows each theme and switches with a click. Applies at once.

- Type: `String`
- Default: `"ermine"`
- Values: `ermine`, `light`, `catppuccin-mocha`, `catppuccin-latte`, `gruvbox-dark`, `gruvbox-light`, `nord`, `tokyo-night`

## fonts

### fonts.default_family

Default font families to use. Whenever "default_family" is used in a font setting, it's replaced with the fonts listed here. If set to an empty value, a system-specific monospace default is used.

- Type: `ListOrValue of Font`
- Default: `[]`
- May be `null`

### fonts.default_size

Default font size to use. Whenever "default_size" is used in a font setting, it's replaced with the size listed here. Valid values are either a float value with a "pt" suffix, or an integer value with a "px" suffix.

- Type: `String`
- Default: `"10pt"`

### fonts.completion.entry

Font used in the completion widget.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Font`
- Default: `"default_size default_family"`

### fonts.completion.category

Font used in the completion categories.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Font`
- Default: `"bold default_size default_family"`

### fonts.tooltip

Font used for tooltips. If set to null, the Qt default is used.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Font`
- Default: `null`
- May be `null`

### fonts.contextmenu

Font used for the context menu. If set to null, the Qt default is used.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Font`
- Default: `null`
- May be `null`

### fonts.debug_console

Font used for the debugging console.

**No effect in Ermine**: qutebrowser's own machinery, which Ermine does not have.

- Type: `Font`
- Default: `"default_size default_family"`

### fonts.downloads

Font used for the downloadbar.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Font`
- Default: `"default_size default_family"`

### fonts.hints

Font used for the hints.

- Type: `Font`
- Default: `"bold default_size default_family"`

### fonts.keyhint

Font used in the keyhint widget.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Font`
- Default: `"default_size default_family"`

### fonts.messages.error

Font used for error messages.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Font`
- Default: `"default_size default_family"`

### fonts.messages.info

Font used for info messages.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Font`
- Default: `"default_size default_family"`

### fonts.messages.warning

Font used for warning messages.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Font`
- Default: `"default_size default_family"`

### fonts.prompts

Font used for prompts.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Font`
- Default: `"default_size sans-serif"`

### fonts.statusbar

Font used in the statusbar.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Font`
- Default: `"default_size default_family"`

### fonts.tabs.selected

Font used for selected tabs.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Font`
- Default: `"default_size default_family"`

### fonts.tabs.unselected

Font used for unselected tabs.

**No effect in Ermine**: Ermine's tab bar, status bar, completion and prompts do not read it yet.

- Type: `Font`
- Default: `"default_size default_family"`

### fonts.web.family.standard

Font family for standard fonts.

- Type: `FontFamily`
- Default: `""`
- May be `null`; per-site (`[[pattern]]`, `:set -u`)

### fonts.web.family.fixed

Font family for fixed fonts.

- Type: `FontFamily`
- Default: `""`
- May be `null`; per-site (`[[pattern]]`, `:set -u`)

### fonts.web.family.serif

Font family for serif fonts.

- Type: `FontFamily`
- Default: `""`
- May be `null`; per-site (`[[pattern]]`, `:set -u`)

### fonts.web.family.sans_serif

Font family for sans-serif fonts.

- Type: `FontFamily`
- Default: `""`
- May be `null`; per-site (`[[pattern]]`, `:set -u`)

### fonts.web.family.cursive

Font family for cursive fonts.

- Type: `FontFamily`
- Default: `""`
- May be `null`; per-site (`[[pattern]]`, `:set -u`)

### fonts.web.family.fantasy

Font family for fantasy fonts.

- Type: `FontFamily`
- Default: `""`
- May be `null`; per-site (`[[pattern]]`, `:set -u`)

### fonts.web.size.default

Default font size (in pixels) for regular text.

- Type: `Int`
- Default: `16`
- Minimum: 1
- Per-site (`[[pattern]]`, `:set -u`)

### fonts.web.size.default_fixed

Default font size (in pixels) for fixed-pitch text.

- Type: `Int`
- Default: `13`
- Minimum: 1
- Per-site (`[[pattern]]`, `:set -u`)

### fonts.web.size.minimum

Hard minimum font size (in pixels).

- Type: `Int`
- Default: `0`
- Minimum: 0
- Per-site (`[[pattern]]`, `:set -u`)

### fonts.web.size.minimum_logical

Minimum logical font size (in pixels) that is applied when zooming out.

- Type: `Int`
- Default: `6`
- Minimum: 0
- Per-site (`[[pattern]]`, `:set -u`)

## bindings

### bindings.key_mappings

Map keys to other keys, so that they are equivalent in all modes. When the key used as dictionary-key is pressed, the binding for the key used as dictionary-value is invoked instead. This is useful for global remappings of keys, for example to map &lt;Ctrl-[&gt; to &lt;Escape&gt;. NOTE: This should only be used if two keys should always be equivalent, i.e. for things like &lt;Enter&gt; (keypad) and &lt;Return&gt; (non-keypad). For normal command bindings, Ermine works differently to vim: You always bind keys to commands, usually via `:bind` or `config.bind()`. Instead of using this setting, consider finding the command a key is bound to (e.g. via `:bind gg`) and then binding the same command to the desired key. Note that when a key is bound (via `bindings.default` or `bindings.commands`), the mapping is ignored.

- Type: `Dict of Key`
- Default: `{ "<Ctrl-6>" = "<Ctrl-^>", "<Ctrl-Enter>" = "<Ctrl-Return>", "<Ctrl-I>" = "<Tab>", "<Ctrl-J>" = "<Return>", "<Ctrl-M>" = "<Return>", "<Ctrl-[>" = "<Escape>", "<Enter>" = "<Return>", "<Shift-Enter>" = "<Return>", "<Shift-Return>" = "<Return>" }`
- May be `null`

### bindings.commands

Keybindings mapping keys to commands in different modes. While it's possible to add bindings with this setting, it's recommended to use `config.bind()` in `config.py` or the `:bind` command, and leave this setting alone. This setting is a dictionary containing mode names and dictionaries mapping keys to commands: `{mode: {key: command}}` If you want to map a key to another key, check the `bindings.key_mappings` setting instead. For modifiers, you can use either `-` or `+` as delimiters, and these names:

- Type: `Dict of Dict`
- Default: `{}`
- May be `null`

## logging

### logging.level.ram

Level for in-memory logs.

**No effect in Ermine**: qutebrowser's own machinery, which Ermine does not have.

- Type: `LogLevel`
- Default: `"debug"`
- Values: `vdebug`, `debug`, `info`, `warning`, `error`, `critical`

### logging.level.console

Level for console (stdout/stderr) logs. Ignored if the `--loglevel` or `--debug` CLI flags are used.

**No effect in Ermine**: qutebrowser's own machinery, which Ermine does not have.

- Type: `LogLevel`
- Default: `"info"`
- Values: `vdebug`, `debug`, `info`, `warning`, `error`, `critical`

## auth

### auth.kerberos.server_allowlist

**Ermine** · Servers Kerberos/NTLM (Negotiate) may authenticate to, as Chromium's --auth-server-allowlist: hostnames or wildcards such as `*.corp.example.com`, no scheme. Empty: no integrated authentication. Needs a restart.

- Type: `List of String`
- Default: `[]`
- Needs a restart

### auth.kerberos.delegate_allowlist

**Ermine** · Servers Kerberos may delegate (forward) the user's credentials to (Chromium's --auth-negotiate-delegate-allowlist). Same syntax as `auth.kerberos.server_allowlist`. Needs a restart.

- Type: `List of String`
- Default: `[]`
- Needs a restart

### auth.entra.enabled

**Ermine** · Ask the macOS Enterprise SSO extension (Company Portal, installed by MDM) for the device's Entra ID sign-in cookies when navigating to an Entra authority and attach them to the request, so the sign-in counts as this managed device. `ermine://sso` shows what the extension answered. No effect where no extension is registered.

- Type: `Bool`
- Default: `true`

### auth.entra.authorities

**Ermine** · Entra ID authority hosts the device sign-in applies to (Firefox's list: the public cloud, sovereign clouds).

- Type: `List of String`
- Default: `["login.microsoftonline.com", "login.microsoft.com", "sts.windows.net", "login.partner.microsoftonline.cn", "login.microsoftonline.de", "login.microsoftonline.us"]`

### auth.cookies.persist_session

**Ermine** · URL patterns whose session cookies (cookies without an expiry) are kept across every restart, e.g. `["*://*.okta.com/*", "*://login.microsoftonline.com/*", "*://jira.example.com/*"]`. Without an entry Ermine treats session cookies as Chrome does: they come back when a start restores the last session (after a crash, `:restart`, an upgrade, or every start with `auto_save.session`) and are deleted at any other start. Persistent cookies, which carry most sign-ins (Google's among them), are always kept and need no entry. Empty: no site is kept beyond that.

- Type: `List of UrlPattern`
- Default: `[]`

### auth.netrc.enabled

**Ermine** · Answer HTTP and proxy authentication challenges from the netrc file (`content.netrc_file`, else `~/.netrc`) before asking.

- Type: `Bool`
- Default: `true`

### auth.client_cert.select

**Ermine** · What to do when a server asks for a client certificate and no `auth.client_cert.rules` entry decides: `ask` (a single matching identity is used without asking), `auto` (the first identity Chromium offers), `never` (continue without a certificate).

- Type: `String`
- Default: `"ask"`
- Values: `ask`, `auto`, `never`

### auth.client_cert.rules

**Ermine** · Client certificate rules: a list of tables with `pattern` (a URL pattern the server must match), and optionally `subject` and `issuer` (text the identity's subject / issuer name must contain). The first rule whose pattern matches picks the first offered identity satisfying it. Example: `[{pattern = "https://*.corp.example.com/*", issuer = "Corp CA"}]`.

- Type: `List of Dict`
- Default: `[]`

## panes

### panes.layout

**Ermine** · How a new tab shows its panes: `tile` (dwm: a master column on the left, the other panes stacked on the right) or `monocle` (the focused pane alone; the others stay open, hidden). `pane-zoom` and `pane-layout` change it per tab.

- Type: `String`
- Default: `"tile"`
- Values: `tile`, `monocle`

### panes.ratio

**Ermine** · The master column's share of a new tab's width (dwm's mfact). `pane-ratio` changes it per tab.

- Type: `Float`
- Default: `0.55`
- Range: 0.1 to 0.9

### panes.masters

**Ermine** · How many panes share the master column of a new tab (dwm's nmaster). `pane-masters` changes it per tab.

- Type: `Int`
- Default: `1`
- Range: 1 to 8

### panes.new_position

**Ermine** · Where `pane-new` puts a pane: `stack` (the bottom of the stack, so the panes on screen keep their places; plyterm's default) or `master` (the master column, dwm's way).

- Type: `String`
- Default: `"stack"`
- Values: `stack`, `master`

### panes.borders

**Ermine** · Draw a border around each pane of a tab, with the focused pane's highlighted. `false` lays panes edge to edge with no gaps.

- Type: `Bool`
- Default: `true`

## passwords

### passwords.save

Offer to save a login when a form with a password is submitted: Ermine asks "Save password for USER on HOST?" (`y` saves, `n` not now, `N` never for this site) and keeps the password in the operating system's secret store (the macOS Keychain, the Secret Service of GNOME Keyring or KWallet on Linux), with the origin (scheme, host and port of the form's frame) and the username. A known username with another password asks to update it. Only on https pages and http pages of this machine (`localhost`, `127.0.0.1`), never in private tabs. `false` never asks; `:password-save` still saves the focused form. Takes URL patterns. Saved logins are filled only on a key press (`:password-fill`, `<Ctrl-Shift-L>`), into a frame of the login's exact origin; `ermine://passwords` lists and deletes them.

- Type: `Bool`
- Default: `true`
- Per-site (`[[pattern]]`, `:set -u`)

## extras

### extras.enabled

Offer the commands of the `ermine-extras` script that ships with Ermine: `:jump` (a fuzzy picker over every tab, pane and bookmark), `:pr` (your open pull requests, through `gh`) and `:term` (a terminal in the local clone of the GitHub repository on the page), bound to `<Space>o`, `<Space>p` and `<Space>T` where those keys are free. The script starts at the first use of one of them and exits after 10 minutes without one, so it costs no process while unused. Skipped when a `startup` entry runs an `ermine-extras` of its own (which then runs as long as Ermine). Its configuration is `extras.toml` in the Ermine home directory. Applies at the next start.

- Type: `Bool`
- Default: `true`
- Needs a restart

## chromium

### chromium.components.enabled

Let Chromium's component updater ask Google (`update.googleapis.com`) at every start for the components Chrome downloads after it is installed: Widevine (DRM video, needed by Netflix, Spotify's web player and the like), the certificate revocation list (CRLSet), Certificate Transparency's log list, and about twenty more. Off (the default since 2.0.0), nothing is asked and nothing downloaded: Chromium uses what it was built with, which is as fresh as Ermine's CEF, and DRM video does not play. Applies at the next start.

- Type: `Bool`
- Default: `false`
- Needs a restart

### chromium.update_check.enabled

Once a day, some seconds after the first page has loaded, ask Google's version history API (`versionhistory.googleapis.com`, a request of under a kilobyte) which Chrome stable releases for this platform are newer than the Chromium Ermine runs on. When there are, the statusbar says so once a day (a security update of the same major, or a newer major) and `ermine://version` shows the latest stable release: the cue to update Ermine, or to ask for a release that carries it. Nothing else is sent; the answer is kept in `cache/chromium-check.json`. Failures (offline, a timeout) are logged at debug level only. Off by default since 2.0.0: a request to Google is opt-in, and Ermine's own releases follow Chromium's security releases (`cargo xtask cef-check`).

- Type: `Bool`
- Default: `false`
