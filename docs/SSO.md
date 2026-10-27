# Corporate sign-in (SSO)

What Ermine does for the sign-in mechanisms corporate sites use, how to configure it, and
what is still to come. Settings live under `auth.*` in `config.toml` (plus a few of
qutebrowser's `content.*` ones); `:help auth.netrc` and friends show the descriptions.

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
`auth.netrc = true` (the default) the netrc file is consulted first and matching entries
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

Chromium's profile (`~/.ermine/cache/default`) keeps cookies with an expiry, localStorage
and IndexedDB, where identity providers store their refresh tokens. The sign-in itself
usually lives in a *session* cookie, which Chromium drops at quit. Ermine keeps session
cookies for the sites you list and deletes the rest at quit and at startup:

```toml
[content.cookies]
persist_session = ["*://*.okta.com/*", "*://login.microsoftonline.com/*", "*://*.atlassian.net/*"]
```

With that, a sign-in lasts as long as the provider's own session policy allows (days to
weeks); without it, until Ermine quits. Nothing else is stored: no passwords, and Kerberos
tickets belong to the OS (`kinit`, `klist`). Private windows keep nothing.

## Proxies

`content.proxy` (qutebrowser's name) is applied at startup: `system` (default), `none`,
`http://host:port`, `socks5://host:port`, or a PAC script as `pac+https://proxy/wpad.dat`
(a plain URL ending in `.pac` works too). Proxy authentication goes through the same
prompt and netrc path as HTTP authentication.

## TLS errors and enterprise CAs

Chromium trusts what the platform trusts: certificates added to the macOS Keychain (System
or login) or to NSS on Linux are honoured. `content.tls.certificate_errors` (`ask`,
`block`, `load-insecurely`) governs the rest.

## Still to come

- Okta FastPass (loopback probe permission and the `com-okta-authenticator:` hand-off).
- Entra ID device headers through the macOS Enterprise SSO extension and the Intune
  broker on Linux (needs an MDM-enrolled device; the IT allowlist entry is Ermine's bundle
  id `com.dhishumb.ermine`).
- WebAuthn beyond USB keys (Touch ID needs Developer ID signing).

The order follows what the work machine shows: the sign-in page's address
(`login.microsoftonline.com` is Entra, `*.okta.com` is Okta) and any error Ermine prints.
