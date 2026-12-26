#!/usr/bin/env python3
"""Small HTTP fixture server for tests/install.sh.

Serves a directory tree at /releases/..., redirects /releases/latest to
/releases/tag/v2.0.0, and throttles v2.2.0 archives so TTY progress and signal
cleanup can be observed without external network access.
"""

from __future__ import annotations

import os
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlsplit


def main() -> int:
    if len(sys.argv) != 4:
        print("usage: fixture_server.py ROOT PORTFILE LOGFILE", file=sys.stderr)
        return 2
    root, portfile, logfile = sys.argv[1:]
    log_lock = threading.Lock()

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.0"

        def log_message(self, format: str, *args: object) -> None:
            return

        def record(self) -> None:
            with log_lock:
                with open(logfile, "a", encoding="utf-8") as log:
                    log.write(f"{self.command} {self.path}\n")

        def send_body(self, status: int, body: bytes, content_type: str, extra: dict[str, str] | None = None) -> None:
            self.send_response(status)
            self.send_header("Content-Type", content_type)
            self.send_header("Content-Length", str(len(body)))
            if extra:
                for key, value in extra.items():
                    self.send_header(key, value)
            self.end_headers()
            if self.command != "HEAD":
                self.wfile.write(body)

        def do_HEAD(self) -> None:
            try:
                self.handle_request(head=True)
            except (BrokenPipeError, ConnectionResetError):
                pass

        def do_GET(self) -> None:
            try:
                self.handle_request(head=False)
            except (BrokenPipeError, ConnectionResetError):
                pass

        def handle_request(self, head: bool) -> None:
            self.record()
            path = urlsplit(self.path).path
            if path == "/releases/latest":
                self.send_response(302)
                self.send_header("Location", "/releases/tag/v2.0.0")
                self.send_header("Content-Length", "0")
                self.end_headers()
                return
            if path.startswith("/releases/tag/"):
                tag = path.rsplit("/", 1)[-1]
                body = f"tag {tag}\n".encode()
                self.send_body(200, body, "text/plain; charset=utf-8")
                return
            relative = path.lstrip("/")
            file_path = os.path.join(root, relative)
            if not os.path.isfile(file_path):
                body = b"not found\n"
                self.send_body(404, body, "text/plain; charset=utf-8")
                return
            with open(file_path, "rb") as handle:
                data = handle.read()
            if path.startswith("/releases/download/v2.2.0/") and path.endswith(".gz"):
                self.send_response(200)
                self.send_header("Content-Type", "application/octet-stream")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                if head:
                    return
                for offset in range(0, len(data), 8):
                    self.wfile.write(data[offset : offset + 8])
                    self.wfile.flush()
                    time.sleep(0.05)
                return
            self.send_body(200, data, "application/octet-stream")

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    port = server.server_address[1]
    with open(portfile, "w", encoding="utf-8") as handle:
        handle.write(str(port))
    try:
        server.serve_forever(poll_interval=0.05)
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
