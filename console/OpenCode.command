#!/bin/bash
set -euo pipefail
umask 077
cd "$(dirname "$0")"
bash Trine.command --connect
url=http://127.0.0.1:14096
host=pi@raspberrypi4.local
options=(-o StrictHostKeyChecking=yes -o ForwardAgent=no -o BatchMode=yes -S "$HOME/.ssh/trine-4176.sock")
test "$(curl --noproxy '*' --max-time 10 -sS -o /dev/null -w '%{http_code}' "$url/api/info")" = 401
if test "${1:-}" = "--check";then
    ssh "${options[@]}" "$host" 'set -eu
    { printf "user = \"opencode:"; ~/.local/bin/trine-accounts opencode; printf "\"\n"; }|curl --unix-socket /run/trine-vm-6/app.sock --noproxy "*" --max-time 12 -fsS -K - -o /dev/null http://127.0.0.1:14096/api/info'
    echo "Private OpenCode login verified"
    exit
fi
echo "Sign in as opencode. The agent has access to files inside its own VM."
read -r -p "Copy the server password to the Mac clipboard? [y/N] " reply
if [[ "$reply" = y || "$reply" = Y ]];then
    ssh "${options[@]}" "$host" '/home/pi/.local/bin/trine-accounts opencode' |pbcopy
fi
open "$url/"
