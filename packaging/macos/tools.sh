#!/bin/bash
# Builds what a Mac doesn't have and Trine needs, for a Mac with Apple silicon, on Linux: sqfstar,
# mkfs.ext4, e2fsck and resize2fs. Usage: packaging/macos/tools.sh OUTPUT_FOLDER
# Needs `zig` in the PATH; `build.sh` next to this sees to that.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$1"
out=$(realpath "$1")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
get() {
    curl -fsSL --retry 3 -o source "$1"
    echo "$2  source" | sha256sum -c --quiet -
    mkdir "$3"
    tar xf source --strip-components=1 -C "$3"
}
mkdir bin
for tool in "cc cc -target aarch64-macos.15.0" "ar ar" "ranlib ranlib"; do
    printf '#!/bin/sh\nexec zig %s "$@"\n' "${tool#* }" >"bin/mac-${tool%% *}"
done
chmod +x bin/*
export PATH=$work/bin:$PATH
jobs=-j${JOBS:-$(nproc)}

get https://github.com/facebook/zstd/releases/download/v1.5.7/zstd-1.5.7.tar.gz \
    eb33e51f49a15e023950cd7825ca74a4a2b43db8354825ac24fc1b7ee09e6fa3 zstd
make -s "$jobs" -C zstd/lib libzstd.a CC=mac-cc AR=mac-ar RANLIB=mac-ranlib UNAME=Darwin

get https://github.com/plougher/squashfs-tools/archive/refs/tags/4.6.1.tar.gz \
    9c4974e07c61547dae14af4ed1f358b7d04618ae194e54d6be72ee126f0d2f53 squashfs
make -s "$jobs" -C squashfs/squashfs-tools mksquashfs CC=mac-cc COMP_DEFAULT=zstd ZSTD_SUPPORT=1 \
    GZIP_SUPPORT=0 XZ_SUPPORT=0 LZO_SUPPORT=0 LZ4_SUPPORT=0 XATTR_SUPPORT=1 XATTR_DEFAULT=1 \
    EXTRA_CFLAGS="-w -I$work/zstd/lib -I$here/include" EXTRA_LDFLAGS="-s -L$work/zstd/lib"
# It goes by the name it is called with.
install squashfs/squashfs-tools/mksquashfs "$out/sqfstar"

get https://cdn.kernel.org/pub/linux/kernel/people/tytso/e2fsprogs/v1.47.3/e2fsprogs-1.47.3.tar.xz \
    857e6ef800feaa2bb4578fbc810214be5d3c88b072ea53c5384733a965737329 e2fsprogs
cd e2fsprogs
./configure -q --host=aarch64-apple-darwin --build="$(uname -m)-linux-gnu" CC=mac-cc AR=mac-ar \
    RANLIB=mac-ranlib BUILD_CC=cc CFLAGS="-O2 -w" LDFLAGS=-s --disable-nls --disable-uuidd \
    --disable-fuse2fs --disable-elf-shlibs --disable-debugfs --disable-imager --disable-defrag \
    --disable-e2initrd-helper --without-libarchive
make -s "$jobs" libs
make -s "$jobs" -C misc mke2fs
make -s "$jobs" -C e2fsck e2fsck
make -s "$jobs" -C resize resize2fs
install misc/mke2fs "$out/mkfs.ext4"
install e2fsck/e2fsck resize/resize2fs "$out/"

# Their licences come with them.
{
    printf '== zstd, which sqfstar is built with\n\n' && cat ../zstd/LICENSE
    printf '\n== sqfstar, from squashfs-tools\n\n' && cat ../squashfs/COPYING
    printf '\n== mkfs.ext4, e2fsck and resize2fs, from e2fsprogs\n\n' && cat NOTICE
} >"$out/tools-licenses"
