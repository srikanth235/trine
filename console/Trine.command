#!/bin/bash
set -euo pipefail
umask 077
cd "$(dirname "$0")"
mkdir -p "$HOME/.ssh"
socket="$HOME/.ssh/trine-4176.sock"
host=pi@raspberrypi4.local
opts=(-o StrictHostKeyChecking=yes -o ForwardAgent=no -o ConnectTimeout=7 -S "$socket")
if [[ "${1:-}" = "--close" ]]; then
  bash Routes.command --stop
  ssh "${opts[@]}" -O exit "$host"
  exit
fi
if ! ssh "${opts[@]}" -O check "$host" 2>/dev/null; then
  ssh "${opts[@]}" -o ExitOnForwardFailure=yes -o ServerAliveInterval=20 -o ServerAliveCountMax=3 \
    -M -fNT -L 127.0.0.1:4176:/run/trine-web.sock \
    -L 127.0.0.1:14096:/run/trine-vm-6/app.sock \
    -L 127.0.0.1:18086:/run/trine-vm-5/app.sock \
    -L 127.0.0.1:4181:/run/trine-vm-3/app.sock \
    -o GatewayPorts=no \
    -L 127.0.0.1:1143:/run/trine-vm-4/imap.sock \
    -L 127.0.0.1:1587:/run/trine-vm-4/submit.sock "$host"
fi
if ! ssh "${opts[@]}" "$host" 'test -S /run/trine-web.sock && test -S /run/trine-broker.sock'; then
  ssh "${opts[@]}" -t "$host" 'sudo systemctl start trine-broker.socket trine-web.socket'
fi
if ! /usr/bin/nc -z 127.0.0.1 18086 2>/dev/null;then
  ssh "${opts[@]}" -O forward -L 127.0.0.1:18086:/run/trine-vm-5/app.sock "$host"
fi
if ! /usr/bin/nc -z 127.0.0.1 14096 2>/dev/null;then
  ssh "${opts[@]}" -O forward -L 127.0.0.1:14096:/run/trine-vm-6/app.sock "$host"
fi
if [[ "${1:-}" = "--connect" ]]; then exit; fi
ticket=$(ssh "${opts[@]}" "$host" 'set -eu
  printf "{\"key\":\"%s\"}" "$(cat /etc/trine/key)" |
    curl --fail --silent --show-error --unix-socket /run/trine-web.sock \
    -H "Origin: http://127.0.0.1:4176" -H "X-Trine: 1" -H "Content-Type: application/json" \
    --data-binary @- http://127.0.0.1:4176/api/ticket' |
  /usr/bin/plutil -extract ticket raw -o - -)
[[ "$ticket" =~ ^[a-f0-9]{64}$ ]]
if [[ "${1:-}" = "--check" ]]; then echo "Trine sign-in available"; exit; fi
open "http://127.0.0.1:4176/#$ticket"
