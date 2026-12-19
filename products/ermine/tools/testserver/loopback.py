"""A loopback (RFC 8252) sign-in, both sides: a CLI's listener on localhost and the
sign-in site that sends the browser back to it. The shape of `claude /login`, `gh auth
login --web` and every other CLI that opens a browser and waits.

    python3 -I tools/testserver/loopback.py [--bind ADDR] [--site-host NAME] [--site-port N]

Prints, flushed, one line each before serving:

    LISTENER http://localhost:PORT/callback      the CLI's redirect_uri (a random free port)
    SITE http://NAME:PORT/                       the sign-in site
    START http://NAME:PORT/authorize?...         what the CLI hands to the browser

and for every request the listener gets, `CALLBACK <path and query>` (the fixture's codes
are fake; a real CLI's would be secrets). `/callback` answers 302 to the site's `/success`
page, as a CLI's listener does; anything else is a 404. `/last` on the listener answers
the last callback's query as text (for a test to read without the log).

The site (`--site-host`, default the first non-loopback address of this machine, so the
page is not on loopback; a name mapped in /etc/hosts is closer to a public site):

- `/authorize?redirect_uri=..&state=..&...` the consent page, with three buttons that do
  what OAuth consent pages do: `#href` sets `location.href` to the redirect URI with
  `code` and `state`; `#form` posts a form to `/consent`, which answers 302 (303 with
  `?status=303`) to it; `#fetch` posts JSON to `/api/consent` and `location.assign`s the
  `redirect` of its answer. `&auto=href|form|fetch` presses one on load (no user gesture).
- `/login?next=URL` a login form with a password field; it posts to `/login`, which
  answers 302 to `next` (a sign-in right before the consent, in the same tab).
- `/success` the page the listener sends the browser to, titled `signed in`.

`--bind` is the listener's address: `127.0.0.1` (default), `::1`, or `both`. Ports are
chosen by the system (`--site-port 0`, the default, too). `--tls DIR` serves the site over
https with `DIR/server.pem` and `DIR/server.key` (a sign-in site is https; a self-signed
certificate needs `ERMINE_TEST_IGNORE_CERT_ERRORS=1`).
"""
import argparse
import html
import http.server
import json
import socket
import ssl
import sys
import threading
import urllib.parse

CODE = "fixture-code-4f2a+/=x"  # characters a redirect must keep (`+`, `/`, `=`)
STATE = "st8-Zq_9.~a"


def say(line):
    sys.stdout.write(line + "\n")
    sys.stdout.flush()


class Base(http.server.BaseHTTPRequestHandler):
    def log_message(self, fmt, *args):
        pass

    def send_page(self, code, title, body="", headers=()):
        data = ("<!doctype html><meta charset=utf-8><title>%s</title>"
                "<body style='font:15px sans-serif;margin:20px'><h1>%s</h1>%s"
                % (html.escape(title), html.escape(title), body)).encode()
        self.send_response(code)
        for k, v in headers:
            self.send_header(k, v)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(data)

    def redirect(self, code, to):
        self.send_response(code)
        self.send_header("Location", to)
        self.send_header("Content-Length", "0")
        self.send_header("Cache-Control", "no-store")
        self.end_headers()

    def body(self):
        n = int(self.headers.get("Content-Length") or 0)
        return self.rfile.read(min(n, 1 << 20)).decode("utf-8", "replace")


class Listener(Base):
    """The CLI's side: records the callback and sends the browser to the success page."""
    last = ""
    site = ""

    def do_GET(self):
        path, _, query = self.path.partition("?")
        if path == "/last":
            data = Listener.last.encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/plain")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
            return
        say("CALLBACK " + self.path)
        if path != "/callback":
            return self.send_page(404, "not found")
        Listener.last = query
        self.redirect(302, Listener.site + "success")


class Site(Base):
    """The sign-in site."""
    redirect_uri = ""

    def callback_url(self, redirect_uri, state):
        sep = "&" if "?" in redirect_uri else "?"
        return redirect_uri + sep + urllib.parse.urlencode({"code": CODE, "state": state})

    def do_GET(self):
        url = urllib.parse.urlsplit(self.path)
        q = urllib.parse.parse_qs(url.query)
        if url.path == "/authorize":
            ru = q.get("redirect_uri", [Site.redirect_uri])[0]
            state = q.get("state", [STATE])[0]
            auto = q.get("auto", [""])[0]
            status = q.get("status", ["302"])[0]
            target = self.callback_url(ru, state)
            body = """
<p>Fixture app wants to sign in as you.</p>
<p><button id=href>Authorize (location.href)</button>
<form id=f method=post action="/consent?status=%(status)s" style="display:inline">
<input type=hidden name=redirect_uri value="%(ru)s"><input type=hidden name=state value="%(state)s">
<button id=form>Authorize (form post)</button></form>
<button id=fetch>Authorize (fetch, then location.assign)</button></p>
<script>
const target = %(target)s;
function go(how) {
  document.title = "authorizing " + how;
  if (how === "href") location.href = target;
  else if (how === "form") document.getElementById("f").submit();
  else fetch("/api/consent", {method: "POST", headers: {"Content-Type": "application/json"},
             body: JSON.stringify({redirect_uri: %(ru_js)s, state: %(state_js)s})})
         .then(r => r.json()).then(j => location.assign(j.redirect))
         .catch(e => { document.title = "fetch failed " + e; });
}
document.getElementById("href").onclick = () => go("href");
document.getElementById("fetch").onclick = () => go("fetch");
document.getElementById("f").onsubmit = () => { document.title = "authorizing form"; };
if (%(auto)s) setTimeout(() => go(%(auto)s), 300);
</script>""" % {
                "status": html.escape(status, quote=True),
                "ru": html.escape(ru, quote=True),
                "state": html.escape(state, quote=True),
                "target": json.dumps(target),
                "ru_js": json.dumps(ru),
                "state_js": json.dumps(state),
                "auto": json.dumps(auto),
            }
            return self.send_page(200, "authorize", body)
        if url.path == "/login":
            nxt = q.get("next", ["/success"])[0]
            body = """
<form id=f method=post action="/login">
<input type=hidden name=next value="%s">
<p><label>Email <input id=user name=username autocomplete=username></label></p>
<p><label>Password <input id=pass name=password type=password autocomplete=current-password></label></p>
<p><button id=go>Sign in</button></p></form>""" % html.escape(nxt, quote=True)
            return self.send_page(200, "login", body)
        if url.path == "/success":
            return self.send_page(200, "signed in", "<p>You can close this tab.</p>")
        return self.send_page(404, "not found")

    def do_POST(self):
        url = urllib.parse.urlsplit(self.path)
        q = urllib.parse.parse_qs(url.query)
        raw = self.body()  # never logged: the login form posts a password
        if url.path == "/login":
            nxt = urllib.parse.parse_qs(raw).get("next", ["/success"])[0]
            return self.redirect(302, nxt)
        if url.path == "/consent":
            form = urllib.parse.parse_qs(raw)
            ru = form.get("redirect_uri", [Site.redirect_uri])[0]
            state = form.get("state", [STATE])[0]
            code = 303 if q.get("status", ["302"])[0] == "303" else 302
            return self.redirect(code, self.callback_url(ru, state))
        if url.path == "/api/consent":
            try:
                j = json.loads(raw)
            except ValueError:
                j = {}
            target = self.callback_url(j.get("redirect_uri", Site.redirect_uri),
                                       j.get("state", STATE))
            data = json.dumps({"redirect": target}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
            return
        return self.send_page(404, "not found")


class V4(http.server.ThreadingHTTPServer):
    daemon_threads = True
    request_queue_size = 64


class V6(V4):
    address_family = socket.AF_INET6

    def server_bind(self):
        self.socket.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 1)
        super().server_bind()


def own_address():
    """This machine's first non-loopback IPv4 address (the route a packet out would take)."""
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    try:
        s.connect(("192.0.2.1", 9))  # TEST-NET-1: nothing is sent
        return s.getsockname()[0]
    except OSError:
        return "127.0.0.1"
    finally:
        s.close()


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--bind", default="127.0.0.1", choices=["127.0.0.1", "::1", "both"])
    p.add_argument("--site-host", default="")
    p.add_argument("--site-port", type=int, default=0)
    p.add_argument("--tls", default="")
    a = p.parse_args()

    servers = []
    if a.bind in ("127.0.0.1", "both"):
        servers.append(V4(("127.0.0.1", 0), Listener))
    if a.bind in ("::1", "both"):
        port = servers[0].server_address[1] if servers else 0
        servers.append(V6(("::1", port), Listener))
    port = servers[0].server_address[1]
    own = own_address()
    site = V4(("0.0.0.0" if own != "127.0.0.1" else "127.0.0.1", a.site_port), Site)
    if a.tls:
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(a.tls + "/server.pem", a.tls + "/server.key")
        site.socket = ctx.wrap_socket(site.socket, server_side=True)
    host = a.site_host or own
    base = "%s://%s:%d/" % ("https" if a.tls else "http", host, site.server_address[1])
    Listener.site = base
    Site.redirect_uri = "http://localhost:%d/callback" % port
    servers.append(site)
    # What a CLI's authorize URL carries: an encoded redirect_uri, `+` for spaces in the
    # scope, a code challenge with `-` and `_`.
    start = base + "authorize?" + urllib.parse.urlencode({
        "code": "true",
        "client_id": "9d1c250a-e61b-44d9-88ed-5944d1962f5e",
        "response_type": "code",
        "redirect_uri": Site.redirect_uri,
        "scope": "org:create_api_key user:profile user:inference",
        "code_challenge": "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM_",
        "code_challenge_method": "S256",
        "state": STATE,
    })
    say("LISTENER " + Site.redirect_uri)
    say("SITE " + base)
    say("START " + start)
    for s in servers[:-1]:
        threading.Thread(target=s.serve_forever, daemon=True).start()
    servers[-1].serve_forever()


if __name__ == "__main__":
    main()
