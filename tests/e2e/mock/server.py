#!/usr/bin/env python3
"""Scripted mock of the fixture API, shared by the end-to-end tests of every generated SDK.

The tests drive it over HTTP:

    POST /__mock/reset              forget recorded requests and queued replies
    POST /__mock/replies            queue replies: [{"status": 200, "body": {...}, "headers": {...}, "drop": false,
                                "stall": false, "delay": 0}]
    GET  /__mock/seen               the recorded requests, oldest first

Every other request is recorded and answered with the next queued reply (500 when none is queued). A reply with
`"drop": true` closes the connection without an answer, which the SDKs see as a network failure. One with
`"stall": true` sends the headers and one byte of the body, then nothing until the client hangs up. `"delay"` waits that
many seconds before the answer. Each answer carries `x-request-id: req_<n>`, where n counts the recorded requests.

Usage: server.py [--port N]. Prints `listening on http://127.0.0.1:<port>` once it accepts connections.
Standard library only.
"""

from __future__ import annotations

import argparse
import json
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qsl, urlsplit

LOCK = threading.Lock()
SEEN: list[dict] = []
REPLIES: list[dict] = []


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, format: str, *args: object) -> None:  # noqa: A002 - signature of the base class
        pass

    def _body(self) -> bytes:
        length = int(self.headers.get("content-length") or 0)
        return self.rfile.read(length) if length else b""

    def _send(self, status: int, body: object | None, headers: dict | None = None) -> None:
        data = b"" if body is None else json.dumps(body).encode()
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        for name, value in (headers or {}).items():
            self.send_header(name, value)
        self.end_headers()
        self.wfile.write(data)

    def _control(self, path: str, raw: bytes) -> None:
        with LOCK:
            if path == "/__mock/reset":
                SEEN.clear()
                REPLIES.clear()
                self._send(200, {"ok": True})
            elif path == "/__mock/replies":
                REPLIES.extend(json.loads(raw or b"[]"))
                self._send(200, {"queued": len(REPLIES)})
            elif path == "/__mock/seen":
                self._send(200, SEEN)
            else:
                self._send(404, {"error": "unknown control path"})

    def _handle(self) -> None:
        url = urlsplit(self.path)
        raw = self._body()
        if url.path.startswith("/__mock/"):
            self._control(url.path, raw)
            return
        try:
            body = json.loads(raw) if raw else None
        except ValueError:
            body = raw.decode("utf-8", "replace")
        with LOCK:
            SEEN.append(
                {
                    "method": self.command,
                    "path": url.path,
                    "query": parse_qsl(url.query, keep_blank_values=True),
                    "headers": {k.lower(): v for k, v in self.headers.items()},
                    "body": body,
                }
            )
            count = len(SEEN)
            reply = REPLIES.pop(0) if REPLIES else {"status": 500, "body": {"error": "no reply queued"}}
        if reply.get("drop"):
            self.close_connection = True
            return
        headers = {"x-request-id": f"req_{count}", **reply.get("headers", {})}
        if reply.get("stall"):
            self.wfile.write(b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 100\r\n\r\n{")
            self.connection.settimeout(10)
            try:
                self.rfile.read(1)
            except OSError:
                pass
            self.close_connection = True
            return
        time.sleep(float(reply.get("delay", 0)))
        try:
            self._send(int(reply.get("status", 200)), reply.get("body"), headers)
        except OSError:
            self.close_connection = True  # the client gave up before the answer

    do_GET = do_POST = do_PUT = do_PATCH = do_DELETE = do_HEAD = _handle


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int, default=0)
    args = parser.parse_args()
    server = ThreadingHTTPServer(("127.0.0.1", args.port), Handler)
    server.daemon_threads = True
    print(f"listening on http://127.0.0.1:{server.server_address[1]}", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    sys.exit(0)


if __name__ == "__main__":
    main()
