# Host side of the runs on a machine that lives on. Sourced from the repository's root, after
# `dir` is set. Needs `tests/host.sh build`, packages from `packaging/build.sh`, and internet once
# for the images.
pull=build/apps/machine
if [ ! -f "$pull/pulled/refs.json" ]; then
    cargo run -q --release -p trine-host --example apps pull "$pull/pulled" \
        mirror.gcr.io/library/nginx:1.28-alpine mirror.gcr.io/library/postgres:18-alpine
fi
mkdir -p "$dir/share/images" "$dir/logs"
cp "$pull/pulled/state/images/"* "$dir/share/images/"
cp "$pull/pulled/refs.json" install.sh tests/machine/*.sh tests/machine/*.py "$dir/share/"
cp "${PACKAGE:-build/packages/trine-amd64.deb}" "$dir/share/trine-amd64.deb"
export HOST_DISK="$dir/system.img" HOST_PIDFILE="$dir/qemu.pid" HOST_MEMORY="${HOST_MEMORY:-4096}"

# Boots the machine and runs PHASE on it. Its output is in logs/PHASE.log.
boot() {
    local phase=$1 code=0 began=$SECONDS
    cp "$2" "$dir/share/run"
    chmod +x "$dir/share/run"
    echo "--- $phase"
    tests/host.sh run "$dir/share" "${3:-900}" >"$dir/logs/$phase.log" 2>&1 || code=$?
    echo "    exit $code after $((SECONDS - began)) s"
    return "$code"
}
# The same, but the power goes when the box says CUT NOW.
boot_and_cut() {
    local phase=$1 log="$dir/logs/$1.log" began=$SECONDS
    cp "$2" "$dir/share/run"
    chmod +x "$dir/share/run"
    echo "--- $phase (power cut)"
    rm -f "$HOST_PIDFILE"
    : >"$log"
    tests/host.sh run "$dir/share" "${3:-900}" >"$log" 2>&1 &
    local run=$!
    while kill -0 "$run" 2>/dev/null; do
        if grep -q '^CUT NOW' "$log"; then
            # On a real machine this is the end of it. The next boot goes on.
            if [ -n "${HERE:-}" ]; then echo b >/proc/sysrq-trigger; fi
            kill -9 "$(cat "$HOST_PIDFILE")"
            wait "$run" || :
            echo "    $(grep '^CUT NOW' "$log" | tr -d '\r') after $((SECONDS - began)) s"
            return 0
        fi
        sleep 0.05
    done
    echo "    ended without a cut"
    return 1
}
