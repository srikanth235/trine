#!/bin/bash
# Boots a VM with one small service and talks to the program inside. Needs /dev/kvm and a static busybox.
# Usage: tests/boot.sh KERNEL INITRAMFS RUNNER
set -euo pipefail
kernel=$(realpath "$1") initramfs=$(realpath "$2") runner=$(realpath "$3")
work=$(mktemp -d)
trap 'kill $vm 2>/dev/null || :; rm -rf "$work"' EXIT
truncate -s 64M "$work/disk"
mkfs.ext4 -qF "$work/disk"
mkdir -p "$work/root/bin"
cp "$(command -v busybox)" "$work/root/bin/busybox"
ln -s busybox "$work/root/bin/sh"
ln -s busybox "$work/root/bin/sleep"
mksquashfs "$work/root" "$work/image" -quiet -no-progress -comp zstd
cat >"$work/machine.json" <<J
{"app":"boot","cpus":2,"memory_mib":256,"kernel":"$kernel","initramfs":"$initramfs",
 "images":["$work/image"],"disk":"$work/disk","dial":null,
 "guest":{"hostname":"boot","web":null,"publish":[],"reach":[],"files":[],"services":[
   {"name":"app","image":0,"argv":["sh","-c","echo hello; sleep 1000"],"env":{},"cwd":"/","user":"",
    "data":["/data"],"ready":null,"stop_signal":15}]}}
J
RUNTIME_DIRECTORY=$work "$runner" "$work/machine.json" </dev/null &
vm=$!
python3 - "$work/control.sock" $vm <<'P'
import json, os, socket, sys, time
def ask(what):
    s = socket.socket(socket.AF_UNIX); s.settimeout(3); s.connect(sys.argv[1])
    s.sendall((json.dumps({"ask": what}) + "\n").encode())
    return json.loads(s.makefile().readline())
start = time.time()
while True:
    try:
        vitals = ask("status")
        if vitals["services"][0]["running"]: break
    except (OSError, ValueError):
        with open(f"/proc/{sys.argv[2]}/stat") as stat:
            if ") Z " in stat.read(): raise SystemExit("the VM ended by itself")
        if time.time() - start > float(os.environ.get("BOOT_WAIT", 30)): raise SystemExit("the VM did not answer")
        time.sleep(0.05)
print(f"answered after {time.time() - start:.2f}s", vitals)
service = vitals["services"][0]
assert service["name"] == "app" and vitals["disk_free_mib"] > 10, vitals
ask("stop")
P
timeout 10 tail --pid=$vm -f /dev/null
echo "booted, answered and stopped"
