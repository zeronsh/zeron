#!/usr/bin/env python3
"""A stand-in for the phone's preview proxy plus the dev server behind it, for
driving the iOS preview screen on the simulator (which shares this Mac's
network) without a second computer or a P2P link.

  scripts/ios/preview-fake-proxy.py [proxy_port] [hostname] [port_file]

It listens on 127.0.0.1:<proxy_port> as an HTTP CONNECT proxy that, like the
real one (docs/preview-networking.md), tunnels CONNECT <hostname>:<proxy_port>
only (anything else is 502; origin-form requests are 400), to a small dev
server on a second port. Every request it serves is printed, so a test can
tell a page that came through the proxy from one that did not.

Then launch a debug build of the demo workspace with
  -demo -fast -route chat:chat-cjk -preview-fake <proxy_port>:<hostname>
(or run ZeronUITests/PreviewFlowTests with TEST_RUNNER_ZERON_PREVIEW_PROXY=
<proxy_port>:<hostname>). With a port_file, the current port is written there
(0 while rebinding) and SIGUSR1 makes it rebind on a new port, the way the
phone's proxy does after a suspend (or set REBIND_AFTER=<seconds> to rebind
once, that long after the first connection); launch with `-preview-fake @<port_file>:<hostname>`
and the app follows it.
"""
import os
import socket
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PROXY_PORT = int(sys.argv[1]) if len(sys.argv) > 1 else 28931
HOSTNAME = sys.argv[2] if len(sys.argv) > 2 else "dev.proj.localhost"
PORT_FILE = sys.argv[3] if len(sys.argv) > 3 else None


def publish(port):
    if PORT_FILE:
        with open(PORT_FILE, "w") as f:
            f.write(str(port))

PAGES = {
    "/": ("Preview home", '<a id="two" href="/two">second page</a> '
          '<a id="other" href="http://localhost:3999/elsewhere">other localhost</a> '
          '<a id="web" href="https://example.com/">web</a>'
          # Subresources aimed at this phone's own loopback: they must reach the
          # proxy (which refuses them), never the `loopback hit` trap below.
          '<img src="http://127.0.0.1:3998/a.png"><img src="http://[::1]:3998/b.png">'
          '<img src="http://localhost:3998/c.png">'
          # ...and WebSockets to it.
          '<script>for (const u of ["ws://127.0.0.1:3998/", "ws://[::1]:3998/", "ws://0.0.0.0:3998/", "ws://localhost:3998/"]) '
          'try { new WebSocket(u) } catch (e) {}</script>'),
    "/two": ("Second page", '<a id="home" href="/">home</a>'),
    "/elsewhere": ("Rerouted localhost", "came through the proxy"),
}


class Dev(BaseHTTPRequestHandler):
    def do_GET(self):
        title, body = PAGES.get(self.path.split("?")[0], ("Not found", ""))
        html = f"<!doctype html><meta name=viewport content='width=device-width'><title>{title}</title><h1>{title}</h1><p>{body}</p><p id=host>{self.headers.get('Host')}</p>"
        data = html.encode()
        self.send_response(200 if title != "Not found" else 404)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
        print(f"dev GET {self.path} Host={self.headers.get('Host')}", flush=True)

    def log_message(self, *args):
        pass


def pipe(a, b):
    try:
        while data := a.recv(65536):
            b.sendall(data)
    except OSError:
        pass
    finally:
        for s in (a, b):
            try:
                s.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass


def serve_client(conn, proxy_port, origin_port):
    try:
        head = b""
        while b"\r\n\r\n" not in head:
            chunk = conn.recv(4096)
            if not chunk:
                return
            head += chunk
        line = head.split(b"\r\n", 1)[0].decode("latin1")
        method, target, _ = line.split(" ", 2)
        print(f"proxy {line}", flush=True)
        if method != "CONNECT":
            conn.sendall(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
            return
        if target.lower() != f"{HOSTNAME}:{proxy_port}":
            conn.sendall(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")
            return
        up = socket.create_connection(("127.0.0.1", origin_port))
        conn.sendall(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        threading.Thread(target=pipe, args=(up, conn), daemon=True).start()
        pipe(conn, up)
    finally:
        conn.close()


def listen(port, origin_port):
    srv = socket.socket()
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(("127.0.0.1", port))
    srv.listen(64)
    srv.settimeout(0.5)  # so the accept loop notices a rebind
    print(f"port {srv.getsockname()[1]}", flush=True)
    publish(srv.getsockname()[1])
    return srv


def trap(family, host):
    """Stands in for a service on this phone's own loopback: any connection
    it sees is a page reaching around the proxy."""
    srv = socket.socket(family)
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    try:
        srv.bind((host, 3998))
    except OSError:
        return
    srv.listen(8)
    while True:
        conn, _ = srv.accept()
        print(f"loopback hit {host}:3998", flush=True)
        conn.close()


def main():
    for family, host in ((socket.AF_INET, "127.0.0.1"), (socket.AF_INET6, "::1")):
        threading.Thread(target=trap, args=(family, host), daemon=True).start()
    origin = ThreadingHTTPServer(("127.0.0.1", 0), Dev)
    origin_port = origin.server_address[1]
    threading.Thread(target=origin.serve_forever, daemon=True).start()
    current = {"srv": listen(PROXY_PORT, origin_port), "port": PROXY_PORT}

    def rebind(*_):
        old = current["srv"]
        current["port"] = 0
        publish(0)
        old.close()
        time.sleep(1.5)  # the phone's listener stays down for a moment
        current["srv"] = listen(0, origin_port)
        current["port"] = current["srv"].getsockname()[1]

    import signal
    signal.signal(signal.SIGUSR1, rebind)
    after = float(os.environ.get("REBIND_AFTER", "0"))
    first = threading.Event()
    print(f"ready proxy={PROXY_PORT} host={HOSTNAME} origin={origin_port}", flush=True)
    while True:
        srv = current["srv"]
        try:
            conn, _ = srv.accept()
        except OSError:
            time.sleep(0.05)
            continue
        if after and not first.is_set():
            first.set()
            threading.Timer(after, rebind).start()
        threading.Thread(target=serve_client, args=(conn, current["port"], origin_port), daemon=True).start()


main()
