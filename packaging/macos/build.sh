#!/bin/bash
# Builds build/packages/trine-macos-arm64.tar.gz, for a Mac with Apple silicon and macOS 15 or newer,
# and beside it the program alone, for a Mac that only reaches a server: trine-macos-arm64.
# This runs on Linux: only Linux builds the small Linux that apps run in, and the rest can be built
# there too. `install.sh` installs the result.
#
# Needs what packaging/build.sh needs for ARM, and Python with venv, for zig: it brings a C compiler
# and linker for macOS. Apple's frameworks aren't in it, so frameworks/ has the names of what Trine
# uses of them. If the linker misses one, add it there.
#
# Nothing that this builds has run on a real Mac yet.
set -euo pipefail
cd "$(dirname "$0")/../.."
here=packaging/macos
restic_version=$(sed -n 's/^restic_version=//p' packaging/build.sh)
out=build/macos
mkdir -p "$out" build/packages

zig=$PWD/build/zig
if [ ! -x "$zig/bin/cargo-zigbuild" ]; then
    python3 -m venv "$zig"
    "$zig/bin/pip" install -q ziglang==0.17.1 cargo-zigbuild==0.25.1
    printf '#!/bin/sh\nexec "%s/bin/python3" -m ziglang "$@"\n' "$zig" >"$zig/bin/zig"
    chmod +x "$zig/bin/zig"
fi
export PATH=$zig/bin:$PATH

# The guest and its kernel are those of the ARM packages for Linux.
arm=build/aarch64
if [ "$(uname -m)" = aarch64 ]; then arm=build; fi
if [ ! -f "$arm/vmlinux" ] || [ -n "$(find kernel -newer "$arm/vmlinux")" ]; then
    MACHINE=aarch64 kernel/build.sh "$arm/vmlinux"
fi
target=${CARGO_TARGET_DIR:-target}
rustup target add aarch64-unknown-linux-musl aarch64-apple-darwin
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld \
    cargo build --locked --release -p trine-guest --target aarch64-unknown-linux-musl
packaging/initramfs.sh "$target/aarch64-unknown-linux-musl/release/trine-guest" "$arm/initramfs"

if [ ! -f "$out/tools/tools-licenses" ] || [ $here/tools.sh -nt "$out/tools/tools-licenses" ]; then
    $here/tools.sh "$out/tools"
fi
MACOSX_DEPLOYMENT_TARGET=15.0 CARGO_TARGET_AARCH64_APPLE_DARWIN_RUSTFLAGS="-Lframework=$PWD/$here/frameworks -Lnative=$PWD/$here/frameworks" \
    cargo zigbuild --locked --release -p trine -p trine-runner --target aarch64-apple-darwin
(cd web && pnpm install --frozen-lockfile && pnpm build)
CGO_ENABLED=0 GOOS=darwin GOARCH=arm64 go install -trimpath -ldflags="-s -w" \
    "github.com/restic/restic/cmd/restic@$restic_version"

all=$out/trine
rm -rf "$all"
programs=$all/files/lib/trine share=$all/files/share/trine
mkdir -p "$all/files/bin" "$programs" "$share/apps" "$share/doc/kernel"
install "$target/aarch64-apple-darwin/release/trine" "$all/files/bin/"
install "$target/aarch64-apple-darwin/release/trine-runner" "$out"/tools/{mksquashfs,mkfs.ext4,e2fsck,resize2fs} \
    "$(go env GOPATH)/bin/darwin_arm64/restic" $here/uninstall "$programs/"
install -m 644 "$arm/vmlinux" "$arm/initramfs" "$programs/"
cp -R web/dist "$share/web"
mkdir "$share/skill"
cp -R skill/trine skill/trine-setup "$share/skill/"
cp apps/*.toml "$share/apps/"
cp docs/{access,operations,alerts,recurring,emergency,gateway,https,identity,request-filter}.md LICENSE "$out/tools/tools-licenses" "$share/doc/"
packaging/licenses.sh "$programs/restic" >"$share/doc/restic-licenses"
# The kernel is Linux, which is GPL. These say how it was built from its published source.
cp kernel/build.sh kernel/config kernel/config-aarch64 "$share/doc/kernel/"
cp -R $here/install $here/trine.entitlements $here/launchd "$all/"
# The settings are the same, but not the words about them.
sed 's|sudo systemctl restart.*|for part in engine web door; do sudo launchctl kickstart -k system/trine.$part; done|; s|/usr/share/doc/trine/|/usr/local/share/trine/doc/|' \
    packaging/config.toml >"$all/config.toml"
tar czf build/packages/trine-macos-arm64.tar.gz --owner=0 --group=0 -C "$out" trine
install "$all/files/bin/trine" build/packages/trine-macos-arm64
(cd build/packages && sha256sum trine-* >SHA256SUMS)
ls -lh build/packages/trine-macos-arm64.tar.gz
