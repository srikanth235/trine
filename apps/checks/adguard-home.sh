# Asks for a name at this server's address at home, as a device there does, and shows the address it gets.
ask() {
    python3 -I - "$1" <<'P'
import socket, struct, sys

line = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
line.connect(("192.0.2.1", 9))  # Nothing is sent. It tells which address leads out.
home = line.getsockname()[0]
line = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
line.settimeout(20)
name = b"".join(bytes([len(part)]) + part.encode() for part in sys.argv[1].split("."))
line.sendto(struct.pack(">6H", 7, 256, 1, 0, 0, 0) + name + b"\0" + struct.pack(">2H", 1, 1), (home, 53))
print(*line.recv(512)[-4:], sep=".")
P
}
seed() { web -H 'Content-Type: application/json' -d '{"rules":["||kept.example^"]}' /control/filtering/set_rules; }
# A rule counts a moment after it's set, and after a start. Until then the name has no address.
blocked() {
    for _ in $(seq 10); do
        if [ "$(ask kept.example)" = 0.0.0.0 ]; then return; fi
        sleep 2
    done
    echo "kept.example isn't blocked"
    return 1
}
verify() {
    has "$(web /control/filtering/status)" '"||kept.example^"'
    blocked
    has "$(web '/control/querylog?search=kept.example')" '"reason":"FilteredBlackList"'
    # Nobody else can set it up. After a start it doesn't even answer.
    has "403 404" "$(web -o /dev/null -w '%{http_code}' /control/install/get_addresses)"
}
