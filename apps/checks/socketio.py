"""Enough of socket.io over a Unix socket to call Uptime Kuma."""
import base64, json, os, socket, struct, sys, time


class Kuma:
    def __init__(self, app, host):
        self.s = socket.socket(socket.AF_UNIX)
        self.s.settimeout(120)
        self.s.connect(f"/run/trine/web/{app}.sock")
        key = base64.b64encode(os.urandom(16)).decode()
        self.s.sendall(
            f"GET /socket.io/?EIO=4&transport=websocket HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\n"
            f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n".encode()
        )
        self.f = self.s.makefile("rb")
        while self.f.readline() not in (b"\r\n", b""):
            pass
        self.events = {}
        self.count = 0
        self.wait(lambda m: m.startswith("0"))
        self.send("40")
        # Kuma listens to nothing until it has sent this.
        self.wait(lambda m: m.startswith('42["loginRequired"'))

    def send(self, text):
        data, mask = text.encode(), os.urandom(4)
        n = len(data)
        head = bytes([0x81]) + (bytes([0x80 | n]) if n < 126 else bytes([0xFE]) + struct.pack(">H", n))
        self.s.sendall(head + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))

    def read(self):
        data = b""
        while True:
            first, n = self.f.read(2)
            if n == 126:
                n = struct.unpack(">H", self.f.read(2))[0]
            elif n == 127:
                n = struct.unpack(">Q", self.f.read(8))[0]
            data += self.f.read(n)
            if first & 0x80:
                return data.decode()

    def wait(self, wanted):
        while True:
            message = self.read()
            if message == "2":
                self.send("3")
            elif message.startswith("42["):
                name, *args = json.loads(message[2:])
                self.events[name] = args
            if wanted(message):
                return message

    def call(self, *event):
        n = self.count
        self.count += 1
        self.send(f"42{n}{json.dumps(event)}")
        answer = self.wait(lambda m: m.startswith(f"43{n}["))
        return json.loads(answer[len(f"43{n}"):])[0]
