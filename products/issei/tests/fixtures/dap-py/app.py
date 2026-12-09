"""A tiny HTTP service for the DAP attach proof (tests/dap_attach.rs).

Standard library only. It answers every GET with one line naming
itself; the test sets a breakpoint on the line marked BREAK and checks
that the debugger stops there. The port is `PORT` (Issei writes it).
"""

import http.server
import os


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        name = os.environ.get("APP_NAME", "dap-py")
        body = f"hello from {name}\n".encode()  # BREAK
        self.send_response(200)
        self.send_header("Content-Type", "text/plain")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


def main():
    port = int(os.environ.get("PORT", "8000"))
    server = http.server.HTTPServer(("127.0.0.1", port), Handler)
    print(f"dap-py listening on 127.0.0.1:{port}", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
