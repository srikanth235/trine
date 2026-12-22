#!/bin/bash
# Boots a VM and talks to the program inside. Needs /dev/kvm.
# Usage: tests/boot.sh KERNEL INITRAMFS RUNNER
set -euo pipefail
kernel=$(realpath "$1") initramfs=$(realpath "$2") runner=$(realpath "$3")
work=$(mktemp -d)
trap 'kill $vm 2>/dev/null || :; rm -rf "$work"' EXIT
truncate -s 64M "$work/disk"
mkfs.ext4 -qF "$work/disk"
cat >"$work/machine.json" <<J
{"app":"boot","cpus":2,"memory_mib":256,"kernel":"$kernel","initramfs":"$initramfs",
 "images":[],"disk":"$work/disk","publish":[],"dial":null,
 "guest":{"hostname":"boot","reach":[],"files":[],"services":[
   {"name":"app","image":0,"argv":["/x"],"env":{},"cwd":"/","user":"","data":[],"ready":null}]}}
J
RUNTIME_DIRECTORY=$work "$runner" "$work/machine.json" </dev/null &
vm=$!
python3 - "$work/control.sock" <<'P'
import json, socket, sys, time
def ask(what):
    s = socket.socket(socket.AF_UNIX); s.settimeout(3); s.connect(sys.argv[1])
    s.sendall((json.dumps({"ask": what}) + "\n").encode())
    return json.loads(s.makefile().readline())
start = time.time()
while True:
    try: vitals = ask("status"); break
    except (OSError, ValueError):
        if time.time() - start > float(__import__("os").environ.get("BOOT_WAIT", 30)): raise SystemExit("the VM did not answer")
        time.sleep(0.05)
print(f"answered after {time.time() - start:.2f}s", vitals)
assert vitals["services"][0]["name"] == "app"
ask("stop")
P
timeout 10 tail --pid=$vm -f /dev/null
echo "booted, answered and stopped"
