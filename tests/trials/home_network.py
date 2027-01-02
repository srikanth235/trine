"""An app and the devices at home, for standalone.py. Each device is a network namespace of this host."""

import contextlib
import http.client
import ipaddress
import json
import os
import socket
import subprocess
import threading
import time
from urllib.parse import urlencode

# A low port that few hosts use. The proxy has no other way to get one than its systemd unit or `trine serve`.
PORT = 453
DEVICES = {"trine-device-a": "10.213.1.2", "trine-device-b": "10.213.1.6"}
TAKEN = f"Port {PORT} at home is taken by another program on this server."

# Says who asked. Its page asks a device something.
APP = r"""
import http.server, json, socket, threading
from urllib.parse import parse_qsl, urlparse
def udp():
    with socket.socket(type=socket.SOCK_DGRAM) as s:
        s.bind(("", 5300))
        while True:
            _, who = s.recvfrom(100)
            s.sendto(who[0].encode(), who)
def tcp():
    with socket.create_server(("", 5300)) as s:
        while True:
            device, who = s.accept()
            with device:
                device.recv(100)
                device.sendall(who[0].encode())
class Page(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        ask = dict(parse_qsl(urlparse(self.path).query))
        said = ""
        if ask:
            try:
                with socket.socket(type=socket.SOCK_DGRAM if "udp" in ask else socket.SOCK_STREAM) as s:
                    s.settimeout(10)
                    s.connect((ask["device"], int(ask["port"])))
                    s.send(b"hello")
                    said = s.recv(100).decode()
            except OSError as e:
                said = type(e).__name__ + " " + str(e)
        self.send_response(200)
        self.end_headers()
        self.wfile.write(json.dumps(said).encode())
for each in (udp, tcp):
    threading.Thread(target=each, daemon=True).start()
http.server.ThreadingHTTPServer(("", 8000), Page).serve_forever()
"""
FILE = f"""
name = "home-check"
title = "Home check"
about = "Checks the home network on this test host."
memory = "128M"
disk = "32M"
web = {{ port = 8000 }}
[home]
reach = ["10.213.1.2:7001", "10.213.1.2:7001/udp", "10.213.1.6:7001", "{{server}}:7001"]
answer = ["{PORT}:5300", "{PORT}:5300/udp"]
[services.app]
image = "docker.io/library/python:3.13-alpine"
command = ["python3", "-uc", {json.dumps(APP)}]
"""


def server():
    """This server's address at home, if it is in a home network at all."""
    with socket.socket(type=socket.SOCK_DGRAM) as s:
        try:
            s.connect(("192.0.2.1", 9))
        except OSError:
            return None
        address = s.getsockname()[0]
    home = ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16")
    return address if any(ipaddress.ip_address(address) in ipaddress.ip_network(n) for n in home) else None


@contextlib.contextmanager
def devices():
    def ip(*args, check=True):
        subprocess.run(["ip", *args], check=check, timeout=15, capture_output=not check)

    try:
        for device, address in DEVICES.items():
            here, link = str(ipaddress.ip_address(address) - 1), "tr-" + device[-1]
            ip("netns", "add", device)
            ip("link", "add", link, "type", "veth", "peer", "name", "eth0", "netns", device)
            ip("addr", "add", here + "/30", "dev", link)
            ip("link", "set", link, "up")
            ip("-n", device, "addr", "add", address + "/30", "dev", "eth0")
            ip("-n", device, "link", "set", "eth0", "up")
            ip("-n", device, "route", "add", "default", "via", here)
        yield
    finally:
        for device in DEVICES:
            ip("netns", "del", device, check=False)


def on(device, kind):
    """A socket of this device. It stays there when this thread comes back."""
    with open("/proc/thread-self/ns/net") as back, open("/run/netns/" + device) as there:
        os.setns(there.fileno(), os.CLONE_NEWNET)
        try:
            s = socket.socket(type=kind)
        finally:
            os.setns(back.fileno(), os.CLONE_NEWNET)
    s.settimeout(10)
    return s


def listen(device):
    """The device says its own name on port 7001."""
    stream, datagrams = on(device, socket.SOCK_STREAM), on(device, socket.SOCK_DGRAM)
    for s in (stream, datagrams):
        s.settimeout(None)
        s.bind(("", 7001))
    stream.listen()

    def tcp():
        while True:
            with stream.accept()[0] as app:
                app.recv(100)
                app.sendall(device.encode())

    def udp():
        while True:
            datagrams.sendto(device.encode(), datagrams.recvfrom(100)[1])

    for each in (tcp, udp):
        threading.Thread(target=each, daemon=True).start()


def call(device, address, kind):
    with on(device, kind) as s:
        s.connect((address, PORT))
        s.send(b"who am I?")
        return s.recv(100).decode()


def check(change, page):
    address = server()
    if not address:
        print("Left out the home network: this host has no private address.", flush=True)
        return

    def app(device, **how):
        conn = http.client.HTTPConnection("127.0.0.1", page, timeout=30)
        with contextlib.closing(conn):
            path = "/?" + urlencode(dict(device=device, port=7001, **how))
            conn.request("GET", path, headers={"Host": f"home-check.localhost:{page}"})
            return json.loads(conn.getresponse().read())

    def works():
        a, b = DEVICES
        assert app(DEVICES[a]) == app(DEVICES[a], udp=1) == a and app(DEVICES[b]) == b
        began = time.monotonic()
        assert "Errno 101" in app("10.213.1.9"), "a device that isn't in the list"
        assert time.monotonic() - began < 2
        with socket.create_server((address, 7001)) as own:
            own.setblocking(False)
            app(address)
            with contextlib.suppress(BlockingIOError):
                own.accept()
                raise AssertionError("The app reached this server")
        for kind in (socket.SOCK_STREAM, socket.SOCK_DGRAM):
            for device, its in DEVICES.items():
                assert call(device, address, kind) == its, "the app sees who asks"

    with devices():
        for device in DEVICES:
            listen(device)
        change("apply", file=FILE.replace("{server}", address))
        try:
            works()
            change("restart", app="home-check")
            works()
            change("stop", app="home-check")
            # This only works when nothing listens there any more.
            with socket.create_server((address, PORT)):
                refused = change("start", expected="rolled_back", app="home-check")
                assert any(TAKEN in step["text"] for step in refused["steps"]), refused["steps"]
        finally:
            change("remove", app="home-check")
    print("Verified an app and two devices at home, over TCP and UDP, through a restart.", flush=True)
