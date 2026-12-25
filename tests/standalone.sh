#!/bin/sh
# Starts Trine without systemd, with a data folder of its own, and checks that the engine answers.
# Needs root, Podman and a built `trine`. Apps run as containers when /dev/kvm is missing.
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
trine=${TRINE:-$root/target/debug/trine}
data=${TRINE_DATA_DIR:-$(mktemp -d /tmp/trine-standalone.XXXXXX)}
pages=${TRINE_PAGES:-$root/web/dist}
programs=${TRINE_PROGRAMS:-$root/target/debug}
export TRINE_DATA_DIR=$data TRINE_PAGES=$pages TRINE_PROGRAMS=$programs TRINE_STANDALONE=1
export TRINE_APPS=$root/apps

cleanup() {
    "$trine" serve --data-dir "$data" --stop >/dev/null 2>&1 || :
}
trap cleanup EXIT

if [ "$(id -u)" != 0 ]; then
    echo "Run this as root." >&2
    exit 1
fi
if [ ! -x "$trine" ]; then
    echo "Build trine first: cargo build" >&2
    exit 1
fi

"$trine" serve --data-dir "$data" >"$data/serve.out" 2>"$data/serve.err" &
pid=$!
i=0
while [ $i -lt 50 ]; do
    if "$trine" doctor --json >/dev/null 2>&1 || [ -S "$data/run/engine.sock" ]; then
        break
    fi
    i=$((i + 1))
    sleep 0.2
done
if [ ! -S "$data/run/engine.sock" ]; then
    echo "The engine didn't start." >&2
    cat "$data/serve.err" "$data/logs/engine.log" 2>/dev/null || :
    exit 1
fi
"$trine" serve --data-dir "$data" --stop
wait "$pid" 2>/dev/null || :
echo "standalone daemon started and stopped."
