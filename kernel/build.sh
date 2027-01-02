#!/bin/bash
# Builds the guest kernel as OUTPUT. With more config files, builds one that adds those options.
# Usage: kernel/build.sh OUTPUT [CONFIG...]     A later file has the last word on an option.
#   MACHINE=aarch64   for ARM, from any computer. Needs gcc-aarch64-linux-gnu on another one.
#   PATCH=file        changes the source first, on top of what is in this folder.
set -euo pipefail
version=6.18.70
sha256=92226180b2aebb92a50e71842f84d94d032ac5bbca38adbb9fd975ddeba4c31c
machine=${MACHINE:-x86_64}
case $machine in
    x86_64) export ARCH=x86_64 result=vmlinux ;;
    # What an ARM machine starts isn't the ELF file.
    aarch64) export ARCH=arm64 result=arch/arm64/boot/Image ;;
    *) echo "There is no kernel for $machine." >&2 && exit 1 ;;
esac
if [ "$(uname -m)" != "$machine" ]; then export CROSS_COMPILE=$machine-linux-gnu-; fi
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$(dirname "$1")"
out=$(realpath "$1")
shift
work=${KERNEL_WORK:-$(mktemp -d)}
mkdir -p "$work"
cat "$here/config" "$here/config-$machine" "$@" |
    awk '/^CONFIG_/ { last[substr($0, 1, index($0, "=") - 1)] = $0 }
        /^# CONFIG_.* is not set$/ { last[$2] = $0 }
        END { for (option in last) print last[option] }' >"$work/config"
cd "$work"
if [ ! -d "linux-$version" ]; then
    curl -fsSL --retry 3 "https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-$version.tar.xz" -o linux.tar.xz
    echo "$sha256  linux.tar.xz" | sha256sum -c -
    tar xf linux.tar.xz
    patch -s -p1 -d "linux-$version" <"$here/folders.patch"
    if [ -n "${PATCH:-}" ]; then patch -s -p1 -d "linux-$version" <"$PATCH"; fi
fi
cd "linux-$version"
export KBUILD_BUILD_USER=trine KBUILD_BUILD_HOST=trine KBUILD_BUILD_TIMESTAMP='1970-01-01'
make -s allnoconfig KCONFIG_ALLCONFIG="$work/config"
missing=$(grep -E '^CONFIG_[A-Z0-9_]+=y' "$work/config" | while read -r line; do grep -qx "$line" .config || echo "$line"; done)
if [ -n "$missing" ]; then
    printf 'The kernel dropped these options:\n%s\n' "$missing" >&2
    exit 1
fi
make -s -j"$(nproc)" "$(basename "$result")"
if [ "$machine" = x86_64 ]; then "${CROSS_COMPILE:-}strip" --strip-debug vmlinux; fi
cp "$result" "$out"
ls -lh "$out"
