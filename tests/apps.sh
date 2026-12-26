#!/bin/bash
# Runs real apps from real images on an emulated box, with the real units. Slow: minutes, not seconds.
# Needs `tests/host.sh build`, build/vmlinux, and internet the first time, for the images.
# Usage: tests/apps.sh [web|miniflux|engine]...    `engine` is all of Trine, used by an agent.
set -euo pipefail
cd "$(dirname "$0")/.."
target=${CARGO_TARGET_DIR:-target}
cargo build --release -p trine-guest --target x86_64-unknown-linux-musl
cargo build --release -p trine-runner
cargo build --release -p trine-host --example apps
cargo build --release -p trine
packaging/initramfs.sh "$target/x86_64-unknown-linux-musl/release/trine-guest" build/initramfs
apps=$target/release/examples/apps

# What the package installs, and the images, which the box can't download itself.
prepare() {
    local dir=build/apps/$1
    shift
    if [ ! -f "$dir/pulled/refs.json" ]; then "$apps" pull "$dir/pulled" "$@"; fi
    cp build/vmlinux build/initramfs "$target/release/trine-runner" packaging/prepare-app "$apps" \
        "$target/release/trine" tests/engine.py tests/machine/decision.py "$dir/"
    cp -R packaging/systemd/. "$dir/"
    cp packaging/sysusers.d/trine.conf "$dir/users.conf"
    cp packaging/tmpfiles.d/trine.conf "$dir/folders.conf"
    cat >"$dir/run" <<'R'
#!/bin/bash
set -euo pipefail
install -Dt /usr/lib/trine vmlinux initramfs trine-runner prepare-app
install -m644 -t /etc/systemd/system trine-*.service
install -Dm644 journald@trine.conf.d/50-trine.conf /usr/lib/systemd/journald@trine.conf.d/50-trine.conf
install -Dm644 systemd-journald@trine.service.d/50-trine.conf /usr/lib/systemd/system/systemd-journald@trine.service.d/50-trine.conf
install -Dt /usr/lib/trine apps
install -t /usr/bin trine
systemd-sysusers "$PWD/users.conf"
systemd-tmpfiles --create "$PWD/folders.conf"
# The stand-in server has a private address, so the proxy here allows that one as well.
mkdir -p /etc/systemd/system/trine-proxy.service.d
printf '[Service]\nExecStart=\nExecStart=/usr/lib/trine/apps proxy\n' >/etc/systemd/system/trine-proxy.service.d/test.conf
install -d -m700 /var/lib/trine
# Exercise the one-time VM cache upgrade on a host without registry access.
cp -r pulled/state/images /var/lib/trine/
systemctl daemon-reload
trap 'journalctl --namespace=+trine --no-pager --quiet --lines=150 -u "trine-*"' ERR
# The direct host example bypasses the engine's systemd dependency.
systemctl start trine-images trine-proxy
mountpoint -q /var/lib/trine/image-store
if [ "$(cat what)" = engine ]; then
    mkdir -p /etc/trine /usr/share/trine/web /usr/share/trine/apps
    echo "<!doctype html>" >/usr/share/trine/web/index.html
    printf '[backup]\nto = "/share/backup"\n' >/etc/trine/config.toml
    systemctl start trine-engine trine-web
    python3 engine.py --long
else
    /usr/lib/trine/apps "$(cat what)"
fi
test -d /var/lib/trine/image-store/images
test -d /var/lib/trine/images
R
    chmod +x "$dir/run"
}
one() {
    echo "$1" >"build/apps/$1/what"
    tests/host.sh run "build/apps/$1" "${APPS_TIME:-600}" 2>&1 | sed "s/^/$1: /"
}
if [ $# = 0 ]; then set -- web miniflux engine; fi
for what in "$@"; do
    case $what in
    web | engine) prepare "$what" mirror.gcr.io/library/nginx:1.28-alpine ;;
    miniflux) prepare miniflux ghcr.io/miniflux/miniflux:2.2.5 mirror.gcr.io/library/postgres:17 ;;
    esac
    # One at a time: an emulated box that has to share the CPUs is too slow to be right.
    one "$what"
done
