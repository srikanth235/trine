#!/bin/bash
# Runs real apps from real images on an emulated box, with the real units. Slow: minutes, not seconds.
# Needs `tests/host.sh build`, build/vmlinux, and internet the first time, for the images.
# Usage: tests/apps.sh [web|miniflux]...
set -euo pipefail
cd "$(dirname "$0")/.."
target=${CARGO_TARGET_DIR:-target}
cargo build --release -p trine-guest --target x86_64-unknown-linux-musl
cargo build --release -p trine-runner
cargo build --release -p trine-host --example apps
packaging/initramfs.sh "$target/x86_64-unknown-linux-musl/release/trine-guest" build/initramfs
apps=$target/release/examples/apps

# What the package installs, and the images, which the box can't download itself.
prepare() {
    local dir=build/apps/$1
    shift
    if [ ! -f "$dir/pulled/refs.json" ]; then "$apps" pull "$dir/pulled" "$@"; fi
    cp build/vmlinux build/initramfs "$target/release/trine-runner" packaging/prepare-app "$apps" "$dir/"
    cp packaging/systemd/* "$dir/"
    cp packaging/sysusers.d/trine.conf "$dir/users.conf"
    cp packaging/tmpfiles.d/trine.conf "$dir/folders.conf"
    cat >"$dir/run" <<'R'
#!/bin/bash
set -euo pipefail
install -Dt /usr/lib/trine vmlinux initramfs trine-runner prepare-app
install -m644 -t /etc/systemd/system trine-*.service
install -Dt /usr/lib/trine apps
systemd-sysusers "$PWD/users.conf"
systemd-tmpfiles --create "$PWD/folders.conf"
# The stand-in server has a private address, so the proxy here allows that one as well.
mkdir -p /etc/systemd/system/trine-proxy.service.d
printf '[Service]\nExecStart=\nExecStart=/usr/lib/trine/apps proxy\n' >/etc/systemd/system/trine-proxy.service.d/test.conf
install -d -m700 /var/lib/trine
cp -r pulled/state/images /var/lib/trine/
systemctl daemon-reload
trap 'journalctl --no-pager --quiet --lines=150 -u "trine-*"' ERR
systemctl start trine-proxy
/usr/lib/trine/apps "$(cat what)"
R
    chmod +x "$dir/run"
}
one() {
    echo "$1" >"build/apps/$1/what"
    tests/host.sh run "build/apps/$1" "${APPS_TIME:-600}" 2>&1 | sed "s/^/$1: /"
}
if [ $# = 0 ]; then set -- web miniflux; fi
for what in "$@"; do
    case $what in
    web) prepare web mirror.gcr.io/library/nginx:1.28-alpine ;;
    miniflux) prepare miniflux ghcr.io/miniflux/miniflux:2.2.5 mirror.gcr.io/library/postgres:17 ;;
    esac
    # One at a time: an emulated box that has to share the CPUs is too slow to be right.
    one "$what"
done
