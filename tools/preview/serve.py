"""Serve only a frozen Styr web build on workspace loopback, without a backend."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import mimetypes
import re
from urllib.parse import urlsplit

ROOT = Path("current").resolve(strict=True)
FILES = {"/": ROOT / "index.html"}
for name in ("demo.js", "demo.css"):
    FILES["/" + name] = ROOT / name
for path in (ROOT / "assets").iterdir():
    if re.fullmatch(r"[A-Za-z0-9._-]+\.(js|css|woff2?)", path.name):
        FILES["/assets/" + path.name] = path

# Load before accepting traffic. A directory switch cannot mix releases.
DATA = {}
for url, path in FILES.items():
    if not path.resolve(strict=True).is_relative_to(ROOT) or path.is_symlink():
        raise ValueError("Unexpected asset")
    DATA[url] = (mimetypes.guess_type(path)[0], path.read_bytes())


class Preview(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass  # No requests or query strings in the journal.

    def do_GET(self):
        self.serve(True)

    def do_HEAD(self):
        self.serve(False)

    def serve(self, send_body):
        if self.headers.get("Host", "").split(":")[0] not in ("localhost", "127.0.0.1"):
            self.send_error(403)
            return
        entry = DATA.get(urlsplit(self.path).path)
        if not entry:
            self.send_error(404)
            return
        mime, data = entry
        self.send_response(200)
        self.send_header("Content-Type", mime or "application/octet-stream")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Referrer-Policy", "no-referrer")
        self.send_header("Content-Security-Policy",
                         "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; "
                         "font-src 'self'; img-src data: blob:; connect-src 'none'; "
                         "frame-ancestors 'none'; base-uri 'none'; form-action 'none'")
        self.end_headers()
        if send_body:
            self.wfile.write(data)


if __name__ == "__main__":
    ThreadingHTTPServer(("127.0.0.1", 18741), Preview).serve_forever()
