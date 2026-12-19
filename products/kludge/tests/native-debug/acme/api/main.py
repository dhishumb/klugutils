"""The api app of the Kludge check's project (real-kludge.sh).

Serves $PORT (what Issei waits on) and, once a second, calls the
nativedemo extension: describe() holds a String and two Vecs (a Rust
breakpoint on its marked line), crunch() spends a while in
Rust with the GIL released (a pause lands on either side). The Python
breakpoint is the print in step() (its marker comment).
"""

import http.server
import os
import threading
import time

import nativedemo


class Quiet(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.end_headers()
        self.wfile.write(b"ok\n")

    def log_message(self, *args):
        pass


def serve(port):
    http.server.ThreadingHTTPServer(("127.0.0.1", port), Quiet).serve_forever()


def step(n):
    xs = [n, n + 1, n + 2]
    label = f"tick-{n}"
    text = nativedemo.describe(label, xs)
    nativedemo.crunch(700)
    print(f"{text}", flush=True)  # BREAK-PY
    return text


def main():
    port = int(os.environ["PORT"])
    threading.Thread(target=serve, args=(port,), daemon=True).start()
    print(f"api pid {os.getpid()} serving on {port}", flush=True)
    n = 0
    while True:
        n += 1
        step(n)
        time.sleep(0.2)


if __name__ == "__main__":
    main()
