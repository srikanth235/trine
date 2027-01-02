#!/bin/bash
# Runs one app for real, as microVMs on an emulated box. Slow: many minutes.
#
#   apps/check.sh NAME                    install, use, stop, start, and look again
#   apps/check.sh NAME SERVICE=TAG...     start from older tags, then update and look again
#
# Needs root, `tests/host.sh build`, `kernel/build.sh build/vmlinux`, and internet for the images.
# What an app does is in apps/checks/NAME.sh. `CHECK_MEMORY` is the box's memory in MiB (6144),
# `CHECK_TIME` how long it may take in seconds (6000).
set -euo pipefail
cd "$(dirname "$0")/.."
if [ $# = 0 ]; then
    sed -n '2,9p' "$0"
    exit 2
fi
name=$1
shift
target=${CARGO_TARGET_DIR:-target}
cargo build --release -q -p trine-guest --target x86_64-unknown-linux-musl
cargo build --release -q -p trine-runner -p trine
cargo build --release -q -p trine-host --example check
packaging/initramfs.sh "$target/x86_64-unknown-linux-musl/release/trine-guest" build/initramfs >/dev/null
check=$target/release/examples/check

dir=build/check/$name
rm -rf "$dir"
mkdir -p "$dir/checks" build/check/store
cp "apps/$name.toml" "$dir/"
cp apps/checks/* "$dir/checks/"
# There is no Pocket ID here. This turns on the app's own sign-in, as its file says to when Pocket ID is down.
without_pocket_id() { if [ -f "apps/checks/$name.sed" ]; then sed -i -f "apps/checks/$name.sed" "$1"; fi; }
without_pocket_id "$dir/$name.toml"
files=("$dir/$name.toml")
old=
if [ $# != 0 ]; then
    old=old.toml
    cp "$dir/$name.toml" "$dir/old.toml"
    for change in "$@"; do
        service=${change%%=*}
        tag=${change#*=}
        # Replace the tag and drop the current version's digest together.
        sed -i "/^\[services\.$service\]\$/,/^image = /s|^\(image = \"[^\"@]*:\)[^\"]*\"|\1$tag\"|" "$dir/old.toml"
    done
    files+=("$dir/old.toml")
fi
"$check" pull build/check/store "$dir/pulled" "${files[@]}"
cp build/vmlinux build/initramfs "$target/release/trine-runner" "$target/release/trine" packaging/prepare-app "$check" "$dir/"
cp -R packaging/systemd/. "$dir/"
cp packaging/sysusers.d/trine.conf "$dir/users.conf"
cp packaging/tmpfiles.d/trine.conf "$dir/folders.conf"
cat >"$dir/run" <<R
#!/bin/bash
set -euo pipefail
install -Dt /usr/lib/trine vmlinux initramfs trine-runner prepare-app check
install -t /usr/bin trine
install -m644 -t /etc/systemd/system trine-*.service
install -Dm644 journald@trine.conf.d/50-trine.conf /usr/lib/systemd/journald@trine.conf.d/50-trine.conf
install -Dm644 systemd-journald@trine.service.d/50-trine.conf /usr/lib/systemd/system/systemd-journald@trine.service.d/50-trine.conf
mkdir -p /etc/systemd/system/trine-proxy.service.d
printf '[Service]\nExecStart=\nExecStart=/usr/lib/trine/check proxy\n' >/etc/systemd/system/trine-proxy.service.d/test.conf
systemd-sysusers "\$PWD/users.conf"
systemd-tmpfiles --create "\$PWD/folders.conf"
install -d -m700 /var/lib/trine
systemctl daemon-reload
trap 'journalctl --namespace=+trine --no-pager --quiet --lines=80 -u "trine-*"' ERR
systemctl start trine-images trine-proxy
mountpoint -q /var/lib/trine/image-store
cp -r pulled/state/images /var/lib/trine/image-store/
/usr/lib/trine/check run $name $old
R
chmod +x "$dir/run"
# A catalog app can request 50 GiB. Its full-size VM copy and the shared
# image quota must fit together. Grow only a disposable copy for emulation,
# leaving the base, any supplied disk and a real test host untouched.
if [ -z "${HERE:-}" ] && [ -z "${HOST_DISK:-}" ]; then
    scratch=$(mktemp -d build/check/host.XXXXXXXX)
    trap 'rm -f "$scratch/root"; rmdir "$scratch"' EXIT
    cp --sparse=always --reflink=auto build/host/root.img "$scratch/root"
    truncate -s '>128G' "$scratch/root"
    e2fsck -fp "$scratch/root" || [ "$?" -eq 1 ]
    resize2fs "$scratch/root"
    export HOST_DISK="$scratch/root"
fi
# What devices at home use is at the box's address there.
if grep -q '^\[home\]' "$dir/$name.toml"; then export HOST_NET=1; fi
HOST_MEMORY=${CHECK_MEMORY:-6144} tests/host.sh run "$dir" "${CHECK_TIME:-6000}"
