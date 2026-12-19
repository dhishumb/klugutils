# Local auth test server

Deterministic stand-in for httpbin / badssl so the request hooks can be verified from server logs.

```sh
tools/testserver/gen-certs.sh /tmp/ermine-certs
python3 -I tools/testserver/server.py /tmp/ermine-certs     # http://127.0.0.1:8781, https://127.0.0.1:8782
```

| Path | Checks |
|---|---|
| `/headers` | logs `X-Ermine-Spike` (injected by `on_before_resource_load` on navigations only) |
| `/auth` | Basic challenge, realm `ermine-spike`; expects `user:passwd` (`ERMINE_TEST_AUTH=user:passwd`) |
| `/redirect?to=URL` | 302 to `URL`; with `ERMINE_TEST_ENTRA_AUTHORITY=127.0.0.1`, `https://127.0.0.1:8782/redirect?to=https://localhost:8782/headers` shows the test sign-in header (`x-ms-RefreshTokenCredential`) reaching the authority and not the next host |
| `https://…:8782/to-http…` | 301 to the same path over `http://` on the requested host: a server that sends https back to http (the HTTPS upgrade falls back instead of looping) |
| `https://…:8782/…` | self-signed server cert (`ERMINE_TEST_IGNORE_CERT_ERRORS=1`), requests a client cert; logs the presented subject |

`loopback.py` is a command-line tool's loopback sign-in (RFC 8252, the shape of `claude
/login`): a listener on `localhost:<random port>` that records `/callback` and answers 302,
and a sign-in site on this machine's own address whose consent page sends the browser
there by `location.href`, a form post answered 302/303, or a `fetch` then
`location.assign`, optionally after a login form. Its docstring has the options;
`tests/smoke.sh` runs it end to end.

To offer a client identity on macOS without touching the login keychain:

```sh
security create-keychain -p ermine /tmp/ermine-certs/test.keychain-db
security set-keychain-settings /tmp/ermine-certs/test.keychain-db
security import /tmp/ermine-certs/client.p12 -k /tmp/ermine-certs/test.keychain-db -P ermine -A -f pkcs12
security list-keychains -d user -s ~/Library/Keychains/login.keychain-db /tmp/ermine-certs/test.keychain-db
# ... test ...
security list-keychains -d user -s ~/Library/Keychains/login.keychain-db
security delete-keychain /tmp/ermine-certs/test.keychain-db
```
