import json, os, subprocess, sys, time, urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

here = os.path.dirname(os.path.abspath(__file__))
# The service: argv 2 when given (["node", "service.js"]), else service.py.
svc_argv = json.loads(sys.argv[2]) if len(sys.argv) > 2 else [
    sys.executable, os.path.join(here, "service.py")]
svc = subprocess.Popen(svc_argv, stdout=subprocess.PIPE, text=True)
svc_port = int(svc.stdout.readline().split()[-1])
others = []
for argv in json.loads(sys.argv[1]):
    try:
        others.append(subprocess.Popen(argv))
    except Exception as e:
        print("could not start %s: %s" % (argv[0], e), flush=True)

def api_crunch_for_earwig(ms):
    end = time.perf_counter() + ms / 1000.0
    t = 0
    while time.perf_counter() < end:
        for i in range(500):
            t += (i * i) % 7
    return t

def fixed_work_for_earwig(n):
    t = 0
    for i in range(n):
        t += (i * i) % 7
    return t

class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        if self.path.startswith("/chain"):
            mine = api_crunch_for_earwig(60)
            with urllib.request.urlopen("http://127.0.0.1:%d/work" % svc_port) as r:
                theirs = r.read().decode()
            out = json.dumps({"api": mine, "service": theirs}).encode()
        elif self.path.startswith("/fixed"):
            out = json.dumps({"n": fixed_work_for_earwig(200000)}).encode()
        else:
            out = b"{}"
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(out)))
        self.send_header("connection", "close")
        self.end_headers()
        self.wfile.write(out)

    def log_message(self, *a):
        pass

server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
print("listening on %d" % server.server_address[1], flush=True)
server.serve_forever()
