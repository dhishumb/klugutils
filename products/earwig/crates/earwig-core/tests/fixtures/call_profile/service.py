import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

def service_crunch_for_earwig(ms):
    end = time.perf_counter() + ms / 1000.0
    t = 0
    while time.perf_counter() < end:
        for i in range(500):
            t += (i * i) % 7
    return t

class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        out = str(service_crunch_for_earwig(200)).encode()
        self.send_response(200)
        self.send_header("content-length", str(len(out)))
        self.send_header("connection", "close")
        self.end_headers()
        self.wfile.write(out)

    def log_message(self, *a):
        pass

server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
print("service on %d" % server.server_address[1], flush=True)
server.serve_forever()
