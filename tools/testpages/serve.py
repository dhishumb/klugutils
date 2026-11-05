"""Static server for the hint/menu test pages (tools/testpages), threaded.

    python3 -I tools/testpages/serve.py [PORT]        # default 8790, binds 127.0.0.1

Any path with a `/land` segment answers 200 with a page titled `landed <raw path>`, so a
test can tell which URL a followed link really loaded; a POST there (the login fixtures)
answers the same, titled `landed POST <raw path>`. Everything else is a static file;
a missing one is a 404 titled `404 not found <path>` (what an SPA route that the server
does not know looks like when it is loaded directly).

`.json` is served as `application/json` and `.md` as `text/markdown` (the viewers'
fixtures in `viewer/`), whatever the system's MIME table says. The query `?plain` serves
a file as `text/plain` (what raw.githubusercontent.com sends), `?csp` adds a strict
`Content-Security-Policy` with `sandbox` (scripts off, no inline styles), `?nosniff`
adds `X-Content-Type-Options: nosniff`, `?attach` adds `Content-Disposition: attachment`;
they combine (`?plain&csp`). `doc.pdf` is the PDF fixture (`make-pdf.py` writes it).
"""
import html
import http.server
import os
import sys
from functools import partial

ROOT = os.path.dirname(os.path.abspath(__file__))


class Handler(http.server.SimpleHTTPRequestHandler):
    def log_message(self, fmt, *args):
        sys.stdout.write("SERVE %s\n" % (fmt % args))
        sys.stdout.flush()

    def _page(self, code, title):
        body = ("<!doctype html><meta charset=utf-8><title>%s</title><h1>%s</h1>"
                % (html.escape(title), html.escape(title))).encode()
        self.send_response(code)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def _flags(self):
        return set(self.path.partition("?")[2].split("&"))

    def guess_type(self, path):
        if "plain" in self._flags():
            return "text/plain; charset=utf-8"
        if path.endswith(".json"):
            return "application/json"
        if path.endswith(".md"):
            return "text/markdown; charset=utf-8"
        return super().guess_type(path)

    def end_headers(self):
        flags = self._flags()
        if "csp" in flags:
            self.send_header("Content-Security-Policy", "default-src 'none'; sandbox")
        if "nosniff" in flags:
            self.send_header("X-Content-Type-Options", "nosniff")
        if "attach" in flags:
            self.send_header("Content-Disposition", "attachment")
        super().end_headers()

    def do_GET(self):
        if "/land" in self.path.split("?")[0]:
            return self._page(200, "landed " + self.path)
        return super().do_GET()

    def do_POST(self):
        # The login fixtures post here: the body is read and dropped (never logged).
        length = int(self.headers.get("Content-Length") or 0)
        self.rfile.read(min(length, 1 << 20))
        if "/land" in self.path.split("?")[0]:
            return self._page(200, "landed POST " + self.path)
        return self._page(404, "404 not found " + self.path)

    def send_error(self, code, message=None, explain=None):
        if code == 404:
            return self._page(404, "404 not found " + self.path)
        return super().send_error(code, message, explain)


class Server(http.server.ThreadingHTTPServer):
    # The default listen backlog of 5 refuses connections when a restored session loads
    # 20 tabs at once (the pages fail with chrome-error://).
    request_queue_size = 128


def main():
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 8790
    srv = Server(
        ("127.0.0.1", port), partial(Handler, directory=ROOT))
    print("serving %s on http://127.0.0.1:%d/" % (ROOT, port), flush=True)
    srv.serve_forever()


if __name__ == "__main__":
    main()
