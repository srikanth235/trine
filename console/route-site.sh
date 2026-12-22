#!/bin/bash
set -euo pipefail
[[ "$1" =~ ^([12]|[7-9]|1[0-6])$ ]]
ssh -o StrictHostKeyChecking=yes -o BatchMode=yes -o ForwardAgent=no -o ConnectTimeout=5 -S "$HOME/.ssh/trine-4176.sock" pi@raspberrypi4.local "bash -s -- $1" <<'SITE'
set -euo pipefail
api(){ curl --unix-socket /run/trine-web.sock --noproxy '*' --max-time 5 -fsS -H "Origin: http://127.0.0.1:4176" -H "X-Trine: 1" -H 'Content-Type: application/json' "$@"; }
base=http://127.0.0.1:4176/api
login=$(printf '{"key":"%s"}' "$(cat /etc/trine/key)"|api --data-binary @- "$base/login")
[[ "$login" =~ \"session\":\"([a-f0-9]{64})\" ]]
session=${BASH_REMATCH[1]}
get(){ printf 'X-Trine-Session: %s\n' "$session" |api -H @- "$@"; }
trap 'get -X POST "$base/logout" >/dev/null' EXIT
get "$base/vms/$1/site"
SITE
