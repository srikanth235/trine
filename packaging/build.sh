#!/bin/bash
# Builds everything from a clean checkout and packs it in build/packages: trine-amd64.deb,
# trine-x86_64.rpm, the program alone for other computers as trine-linux-x86_64, and SHA256SUMS.
#
# MACHINE=aarch64 builds for 64-bit ARM, such as a Raspberry Pi, from any computer:
# trine-arm64.deb, trine-aarch64.rpm and trine-linux-aarch64. SHA256SUMS has every file that is there.
#
# The packages need the glibc of the system they are built on, or newer. Releases are built on
# Ubuntu 22.04 (glibc 2.35), so that they run on Debian 12+, Ubuntu 22.04+ and current Fedora.
#
# Needs: Rust with rustup, Node with pnpm, Go, and on Debian or Ubuntu:
#   apt-get install build-essential flex bison bc libelf-dev cpio curl xz-utils
# and for ARM from another computer:
#   apt-get install gcc-aarch64-linux-gnu libc6-dev-arm64-cross
set -euo pipefail
cd "$(dirname "$0")/.."
nfpm_version=v2.49.2
# Backups need 0.16 or newer, and Debian 12 and Ubuntu 22.04 have older ones. So the package
# brings its own.
restic_version=v0.19.1

machine=${MACHINE:-$(uname -m)}
case $machine in
    x86_64) arch=amd64 ;;
    aarch64) arch=arm64 ;;
    *) echo "Trine has no packages for $machine." >&2 && exit 1 ;;
esac
# What is built for another machine than this one goes to a folder of its own.
out=build cross=
if [ "$machine" != "$(uname -m)" ]; then out=build/$machine cross=$machine-linux-gnu-; fi

missing=()
for tool in cargo rustup pnpm go cc "${cross}gcc" make flex bison bc cpio curl xz "${cross}objdump"; do
    command -v "$tool" >/dev/null || missing+=("$tool")
done
if [ ${#missing[@]} -gt 0 ]; then
    echo "Missing: ${missing[*]}. See the top of packaging/build.sh." >&2
    exit 1
fi

# The kernel takes minutes, so it is only built when it or its recipe changed.
if [ ! -f "$out/vmlinux" ] || [ -n "$(find kernel -newer "$out/vmlinux")" ]; then
    MACHINE=$machine kernel/build.sh "$out/vmlinux"
fi
target=${CARGO_TARGET_DIR:-target}
programs=$target/release guest=$machine-unknown-linux-musl to=()
rustup target add "$guest"
if [ -n "$cross" ]; then
    gnu=$machine-unknown-linux-gnu upper=$(echo "$machine" | tr a-z A-Z)
    rustup target add "$gnu"
    export "CARGO_TARGET_${upper}_UNKNOWN_LINUX_GNU_LINKER=${cross}gcc"
    export "CARGO_TARGET_${upper}_UNKNOWN_LINUX_MUSL_LINKER=rust-lld"
    programs=$target/$gnu/release to=(--target "$gnu")
fi
cargo build --locked --release -p trine-guest --target "$guest"
packaging/initramfs.sh "$target/$guest/release/trine-guest" "$out/initramfs"
cargo build --locked --release -p trine -p trine-runner "${to[@]}"
(cd web && pnpm install --frozen-lockfile && pnpm build)

# Go checks what it downloads against its public checksum database. It keeps programs for another
# machine in a folder of their own.
CGO_ENABLED=0 GOARCH=$arch go install -trimpath -ldflags="-s -w" "github.com/restic/restic/cmd/restic@$restic_version"
built=$(go env GOPATH)/bin
if [ "$(go env GOARCH)" != "$arch" ]; then built=$built/linux_$arch; fi
install -D "$built/restic" "$out/bin/restic"

if command -v nfpm >/dev/null; then
    nfpm=nfpm
else
    GOBIN=$PWD/build/bin go install "github.com/goreleaser/nfpm/v2/cmd/nfpm@$nfpm_version"
    nfpm=$PWD/build/bin/nfpm
fi
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
glibc=$("${cross}objdump" -T "$programs/trine" "$programs/trine-runner" |
    grep -o 'GLIBC_[0-9.]*' | cut -d_ -f2 | sort -V | tail -1)

deb=trine-$arch.deb rpm=trine-$machine.rpm
rm -rf "$out/stage" "build/packages/$deb" "build/packages/$rpm"
mkdir -p "$out/stage/apps" build/packages
packaging/licenses.sh "$out/bin/restic" >"$out/stage/restic-licenses"
# App files for the catalog, if the repository has any.
find apps -name '*.toml' -exec cp {} "$out/stage/apps/" \; 2>/dev/null || :
sed "s/@VERSION@/$version/; s/@GLIBC@/$glibc/; s/@ARCH@/$arch/; s/@MACHINE@/$machine/; s|@PROGRAMS@|$programs|; s|@OUT@|$out|" \
    packaging/nfpm.yaml >"$out/nfpm.yaml"
"$nfpm" package --config "$out/nfpm.yaml" --packager deb --target "build/packages/$deb"
"$nfpm" package --config "$out/nfpm.yaml" --packager rpm --target "build/packages/$rpm"
install "$programs/trine" "build/packages/trine-linux-$machine"
(cd build/packages && sha256sum trine-* >SHA256SUMS)
echo "Trine $version for $machine, for glibc $glibc and newer:"
ls -lh "build/packages/$deb" "build/packages/$rpm"
