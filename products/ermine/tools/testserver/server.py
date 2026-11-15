import base64, http.server, json, ssl, sys, threading, urllib.parse
AUTH = base64.b64encode(b"user:passwd").decode()
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, fmt, *a): pass
    def do_GET(self):
        cert = None
        if isinstance(self.connection, ssl.SSLSocket):
            cert = self.connection.getpeercert()
        if self.path.startswith("/auth"):
            if self.headers.get("Authorization") != "Basic " + AUTH:
                print(f"SERVER {self.path}: 401 (Authorization={self.headers.get('Authorization')!r})", flush=True)
                self.send_response(401); self.send_header("WWW-Authenticate", 'Basic realm="ermine-spike"')
                self.send_header("Content-Type","text/plain"); self.end_headers(); self.wfile.write(b"need auth"); return
            print(f"SERVER {self.path}: 200 authenticated as user", flush=True)
        if self.path.startswith("/to-http") and isinstance(self.connection, ssl.SSLSocket):
            # A server that sends https back to http (the HTTPS upgrade's loop case).
            to = "http://" + (self.headers.get("Host") or "127.0.0.1").split(":")[0] + self.path
            print(f"SERVER {self.path}: 301 to {to}", flush=True)
            self.send_response(301); self.send_header("Location", to); self.send_header("Content-Length", "0"); self.end_headers(); return
        if self.path.startswith("/redirect"):
            to = urllib.parse.parse_qs(urllib.parse.urlparse(self.path).query).get("to", ["/headers"])[0]
            print(f"SERVER {self.path}: 302 to {to} x-ms-RefreshTokenCredential={self.headers.get('x-ms-RefreshTokenCredential')!r}", flush=True)
            self.send_response(302); self.send_header("Location", to); self.send_header("Content-Length", "0"); self.end_headers(); return
        body = json.dumps({"path": self.path, "headers": dict(self.headers), "client_cert": cert}, indent=1).encode()
        print(f"SERVER {self.path}: X-Ermine-Spike={self.headers.get('X-Ermine-Spike')!r} x-ms-RefreshTokenCredential={self.headers.get('x-ms-RefreshTokenCredential')!r} client_cert={(cert or {}).get('subject')!r}", flush=True)
        self.send_response(200); self.send_header("Content-Type","text/plain"); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
def serve(port, tls):
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", port), H)
    if tls:
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(tls + "/server.pem", tls + "/server.key")
        ctx.load_verify_locations(tls + "/ca.pem")
        ctx.verify_mode = ssl.CERT_OPTIONAL
        srv.socket = ctx.wrap_socket(srv.socket, server_side=True)
    srv.serve_forever()
threading.Thread(target=serve, args=(8781, None), daemon=True).start()
serve(8782, sys.argv[1])
