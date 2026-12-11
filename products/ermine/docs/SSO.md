# Corporate sign-in (SSO)

What Ermine does for the sign-in mechanisms corporate sites use, how to configure it, and
what is still to come. Settings live under `auth.*` in `config.toml` (plus a few of
qutebrowser's `content.*` ones); `:help auth.netrc.enabled` and friends show the
descriptions. Two were renamed in 0.24.0: `auth.netrc` is now `auth.netrc.enabled` and
`content.cookies.persist_session` is now `auth.cookies.persist_session`; 1.0.0 removed the
old names, and a config that still uses them gets a warning that names the new one.

## Kerberos and NTLM (Negotiate)

Chromium does integrated authentication through the platform's GSS-API: on macOS the
system Kerberos (`GSS.framework`, tickets from `kinit` or the Kerberos SSO extension), on
Linux `libgssapi_krb5` (tickets from `kinit`; `klist` shows them). Chromium only uses it
for servers on an allowlist:

```toml
[auth.kerberos]
server_allowlist = ["*.corp.example.com", "intranet"]      # --auth-server-allowlist
delegate_allowlist = ["*.corp.example.com"]               # --auth-negotiate-delegate-allowlist
```

Both are Chromium command-line switches, so they need a restart. The environment variable
`ERMINE_AUTH_SERVER_ALLOWLIST` overrides the first for a one-off run. Chromium's auth
preferences cannot be changed at runtime through CEF in this build (verified), so there is
no `:set` path for these.

## HTTP and proxy authentication

A `401`/`407` challenge shows a username and password prompt in the statusbar. With
`auth.netrc.enabled = true` (the default) the netrc file is consulted first and matching entries
answer without asking:

```
# ~/.netrc, or the file named by content.netrc_file
machine intranet.corp.example.com login alice password s3cret
default login guest password guest
```

## Client certificates

When a server requests a client certificate, Chromium offers the identities it finds in
the macOS Keychain (including smart cards through CryptoTokenKit) or in NSS
(`~/.pki/nssdb`, PKCS#11 modules) whose issuer the server accepts. Ermine decides:

```toml
[auth.client_cert]
select = "ask"            # ask (one match is used without asking) | auto | never
rules = [
  {pattern = "https://*.corp.example.com/*", issuer = "Corp Issuing CA"},
  {pattern = "https://vpn.example.com/*", subject = "alice"},
]
```

The first rule whose `pattern` matches the server picks the first offered identity whose
subject / issuer contain the given text; otherwise `select` applies. `ask` shows a chooser
in the statusbar. To add a PKCS#12 identity on macOS: `security import cert.p12 -k
~/Library/Keychains/login.keychain-db -P <password> -A`; on Linux: `pk12util -d
sql:$HOME/.pki/nssdb -i cert.p12`.

## Staying signed in

Chromium's profile (`cache/cef/Default` in Ermine's folder) keeps cookies with an expiry,
localStorage and IndexedDB, where identity providers store their refresh tokens. Ermine
keeps all of them across quits, restarts, crashes and closed tabs; Google's sign-in
(`.google.com` cookies such as `SID` and `__Secure-1PSID`, valid for a year or more) is one
of them and needs nothing configured. Cookies reach the disk within about 5 seconds, so a
killed Ermine keeps a sign-in it finished.

Some sign-ins live in a *session* cookie (no expiry). Ermine treats those as Chrome does:
they come back when your tabs come back (after a crash, `:restart`, an upgrade, or at
every start with `auto_save.session = true`) and are deleted at any other start. To keep a
site's session cookies whatever the start, list it:

```toml
[auth.cookies]
persist_session = ["*://*.okta.com/*", "*://login.microsoftonline.com/*", "*://*.atlassian.net/*"]
```

With that, a sign-in lasts as long as the provider's own session policy allows (days to
weeks). Nothing else is stored: no passwords, and Kerberos tickets belong to the OS
(`kinit`, `klist`). Private tabs keep nothing. `content.retention.forget_after`, off by
default, is the one setting that forgets sign-ins on purpose
([CONFIG.md](CONFIG.md#forgetting-sites)).

## Proxies

`content.proxy` (qutebrowser's name) is applied at startup: `system` (default), `none`,
`http://host:port`, `socks5://host:port`, or a PAC script as `pac+https://proxy/wpad.dat`
(a plain URL ending in `.pac` works too). Proxy authentication goes through the same
prompt and netrc path as HTTP authentication.

## TLS errors and enterprise CAs

Chromium trusts what the platform trusts: certificates added to the macOS Keychain (System
or login) or to NSS on Linux are honoured. `content.tls.certificate_errors` (`ask`,
`block`, `load-insecurely`) governs the rest.

## Entra ID device sign-in (macOS)

Signing in with your email and the Authenticator push works like in any browser. What a
*managed* Mac adds is the device: the Microsoft Enterprise SSO extension (installed by
MDM together with Company Portal) holds the device's sign-in state and hands it to
browsers that ask. Ermine asks on every navigation to an Entra authority
(`auth.entra.authorities`: `login.microsoftonline.com` and the sovereign clouds) with the
same request Firefox makes (`get_sso_cookies`, protocol version 4) and attaches the
returned `prt_headers` and `device_headers` to the request. With that, Entra sees the
managed device: no password when the device already has a session, and Conditional
Access policies that require a compliant device pass.

`ermine://sso` shows whether an extension is registered for each authority and what it
answered on every attempt. The three outcomes:

- *headers attached*: it works.
- *no SSO extension registered for this host*: the Mac has no Enterprise SSO profile, or
  the extension does not answer Ermine. IT must add Ermine's bundle id
  `com.dhishumb.ermine` to the extension configuration (`AppAllowList` or
  `AppPrefixAllowList` in the MDM profile, or `Enable_SSO_On_All_ManagedApps`).
- *extension error* with a code: show it to IT with the bundle id; the extension may
  also require the app to be signed with a Team ID it knows.

`auth.entra.enabled = false` turns the hook off. The navigation never waits more than 5 s.

## Still to come

- The Intune broker on Linux (`com.microsoft.identity.Broker1` over D-Bus) for the same
  device headers.
- Okta FastPass, if ever needed (loopback probe permission and the
  `com-okta-authenticator:` hand-off).
- WebAuthn beyond USB keys (Touch ID needs Developer ID signing).
