# What the runs on a machine that lives on have in common. Sourced on the emulated box.
set -Eeuo pipefail
cd /share
export DEBIAN_FRONTEND=noninteractive
password="a password of the owner"
trap 'echo "FAILED at line $LINENO of ${BASH_SOURCE[0]}"; journalctl -b --no-pager --quiet --lines=60 -u "trine-*"' ERR

step() { echo; echo "== $* (up $(cut -d' ' -f1 /proc/uptime) s)"; }
no() { if "$@"; then echo "still true: $*"; return 1; fi; }
# `trine` is what ana's agents run. `command trine` is root's.
trine() { runuser -u ana -- env HOME=/home/ana trine "$@"; }
ask() { curl -fsS -H "Authorization: Bearer ${token:-}" -d "$1" http://localhost:7474/api; }
# A value out of JSON on the input, as a Python expression on `j`.
json() { python3 -c "import json,sys; j=json.load(sys.stdin); print($1)"; }
sign_in() {
    token=
    token=$(ask "{\"op\":\"sign_in\",\"password\":\"$password\"}" | json 'j["token"]')
}

# A box with the package, a password and an agent's user.
new_box() {
    step install
    # What Trine needs is there. Without a network, apt doesn't look for more.
    [ ! -e /sys/class/net/eth0 ] || ip link set eth0 down
    sh install.sh ./trine-amd64.deb >install.out 2>&1 || { cat install.out; false; }
    [ ! -e /sys/class/net/eth0 ] || ip link set eth0 up
    local code
    code=$(sed -n 's|.*/set-up#\([0-9a-f-]*\).*|\1|p' install.out)
    ask "{\"op\":\"set_up\",\"code\":\"$code\",\"password\":\"$password\"}" >/dev/null
    useradd -m ana
    cp terminal.py /home/ana/
    # Stands in for Claude Code.
    mkdir -p /home/ana/.local/bin
    printf '#!/bin/sh\n' >/home/ana/.local/bin/claude
    chmod 755 /home/ana/.local/bin/claude
    chown -R ana: /home/ana
    runuser -u ana -- env HOME=/home/ana python3 /home/ana/terminal.py "$password" trine connect-agents claude >connect.out || { cat connect.out; false; }
    sign_in
}
images() { cp images/* /var/lib/trine/image-store/images/; }

# Only the fixture owner can sign in. Never pass its session to the agent process.
review_fixture() {
    local id=$1 proof secrets=${fixture_secrets:-}
    if [ -z "$secrets" ]; then secrets='{}'; fi
    shift
    sign_in
    proof=$(trine change "$id" --json | python3 /share/decision.py "$secrets" "$@") || return 1
    ask "$proof" >/dev/null
}

# Follows the change that a command made to its end. Gives the exit code of `trine wait`. What the
# change does by itself, like the parts of a plan, is newer.
follow() {
    local code=0 id
    "$@" || code=$?
    id=$(newest)
    if [ "$code" = 3 ]; then
        review_fixture "$id" "${@:2}" || return 1
        code=5
    fi
    while [ "$code" = 5 ]; do
        code=0
        trine wait "$id" >/dev/null || code=$?
    done
    return "$code"
}
# Has backups go to a place, and waits for the first one there. What opens it is JSON.
back_up_to() {
    local fixture_secrets=${2:-}
    follow trine backup-to "$1" --why "For the test" >place.out || { cat place.out; steps "$(newest)"; return 1; }
    for _ in $(seq 600); do
        case $(trine changes --limit 1 --json | json 'j["changes"][0]["action"]["do"]+" "+j["changes"][0]["state"]') in
        "backup running" | backup_to*) sleep 1 ;;
        "backup done") return 0 ;;
        *) break ;;
        esac
    done
    echo "the first backup in $1 didn't work:"
    steps "$(newest)"
    return 1
}
newest() { trine changes --limit 1 --json | json 'j["changes"][0]["id"]'; }
change_state() { trine change "$1" --json | json 'j["state"]'; }
steps() { trine change "$1" --json | json '"\n".join(s["text"] for s in j["steps"])'; }
# Applies a file, approving as the owner when it has to be. Secrets are JSON.
install_app() {
    images
    local code=0 fixture_secrets=${2:-}
    follow trine apply "$1" --why "For the test" >apply.out || code=$?
    if [ "$code" != 0 ]; then
        cat apply.out
        steps "$(newest)"
        return "$code"
    fi
}
health() { trine status --json | json '" ".join(a["name"]+"="+a["health"] for a in j["apps"])'; }
all_healthy() {
    local n=0
    for _ in $(seq "${1:-150}"); do
        if [ "$(health | grep -o healthy | wc -l)" = "${2:-2}" ]; then return; fi
        sleep 2
    done
    echo "not healthy: $(health)"
    trine status
    return 1
}
# The newest number that an app's writer printed since the machine started.
count() {
    trine logs "$1" --lines 500 --json | python3 -c '
import json, re, sys
booted = int(re.search(r"btime (\d+)", open("/proc/stat").read())[1])
lines = [l["text"] for l in json.load(sys.stdin)["lines"] if l["at"] >= booted]
found = [l.split()[1] for l in lines if l.startswith(sys.argv[1] + " ")]
print(found[-1] if found else "")' "$2"
}
# Waits until it printed one.
counted() {
    local n
    for _ in $(seq 90); do
        n=$(count "$1" "$2" || :)
        if [ -n "$n" ]; then echo "$n"; return; fi
        sleep 2
    done
    echo "$1 never wrote" >&2
    return 1
}
