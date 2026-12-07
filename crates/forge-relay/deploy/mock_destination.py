"""Recording mock destination for the relay rehearsal.

Records, per POST: the SHA-256 of the body, whether X-Signature is a
valid HMAC of the exact bytes under the (throwaway) route secret, the Host
header, and whether Content-Type arrived as the sender set it (the route
forwards it from its allow-list). It stores digests only, never bodies, in an append-only file on a
volume, so the counts survive `docker compose stop`.

GET /stats returns the aggregate counts as JSON.
"""

import hashlib
import hmac
import json
import os
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

SECRET = os.environ["MOCK_SIGNED_SECRET"].encode()
EXPECTED_HOST = os.environ.get("MOCK_EXPECTED_HOST", "")
LOG = os.environ.get("MOCK_LOG", "/data/deliveries.log")
LOCK = threading.Lock()


class Handler(BaseHTTPRequestHandler):
    def do_POST(self):  # noqa: N802
        length = int(self.headers.get("Content-Length", "0"))
        body = self.rfile.read(length)
        given = self.headers.get("X-Signature", "")
        expected = "sha256=" + hmac.new(SECRET, body, hashlib.sha256).hexdigest()
        sig_ok = hmac.compare_digest(given, expected)
        host_ok = self.headers.get("Host", "") == EXPECTED_HOST
        ct_ok = self.headers.get("Content-Type", "") == "application/json"
        line = f"{hashlib.sha256(body).hexdigest()} {int(sig_ok)} {int(host_ok)} {int(ct_ok)}\n"
        with LOCK, open(LOG, "a", encoding="ascii") as f:
            f.write(line)
        self.send_response(200)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def do_GET(self):  # noqa: N802
        if self.path != "/stats":
            self.send_response(404)
            self.end_headers()
            return
        digests, bad_sig, bad_host, bad_ct = [], 0, 0, 0
        with LOCK:
            if os.path.exists(LOG):
                with open(LOG, encoding="ascii") as f:
                    for line in f:
                        digest, sig_ok, host_ok, ct_ok = line.split()
                        digests.append(digest)
                        bad_sig += sig_ok == "0"
                        bad_host += host_ok == "0"
                        bad_ct += ct_ok == "0"
        out = json.dumps(
            {
                "requests": len(digests),
                "unique": len(set(digests)),
                "duplicates": len(digests) - len(set(digests)),
                "bad_signature": bad_sig,
                "wrong_host": bad_host,
                "wrong_content_type": bad_ct,
            }
        ).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(out)))
        self.end_headers()
        self.wfile.write(out)

    def log_message(self, *_args):
        pass


if __name__ == "__main__":
    ThreadingHTTPServer(("0.0.0.0", 9000), Handler).serve_forever()
