#!/bin/bash
# Builds everything from a clean checkout and packs it: build/packages/trine-amd64.deb,
# trine-x86_64.rpm and SHA256SUMS.
#
# The packages need the glibc of the system they are built on, or newer. Releases are built on
# Ubuntu 22.04 (glibc 2.35), so that they run on Debian 12+, Ubuntu 22.04+ and current Fedora.
#
# Needs: Rust with rustup, Node with pnpm, Go, and on Debian or Ubuntu:
#   apt-get install build-essential flex bison bc libelf-dev cpio curl xz-utils
set -euo pipefail
cd "$(dirname "$0")/.."
nfpm_version=v2.49.2
# Backups need 0.16 or newer, and Debian 12 and Ubuntu 22.04 have older ones. So the package
# brings its own.
restic_version=v0.19.1

missing=()
for tool in cargo rustup pnpm go cc make flex bison bc cpio curl xz objdump; do
    command -v "$tool" >/dev/null || missing+=("$tool")
done
if [ ${#missing[@]} -gt 0 ]; then
    echo "Missing: ${missing[*]}. See the top of packaging/build.sh." >&2
    exit 1
fi

# The kernel takes minutes, so it is only built when it or its recipe changed.
if [ ! -f build/vmlinux ] || [ kernel/config -nt build/vmlinux ] || [ kernel/build.sh -nt build/vmlinux ]; then
    kernel/build.sh build/vmlinux
fi
target=${CARGO_TARGET_DIR:-target}
rustup target add x86_64-unknown-linux-musl
cargo build --locked --release -p trine-guest --target x86_64-unknown-linux-musl
packaging/initramfs.sh "$target/x86_64-unknown-linux-musl/release/trine-guest" build/initramfs
cargo build --locked --release -p trine -p trine-runner
(cd web && pnpm install --frozen-lockfile && pnpm build)

# Go checks what it downloads against its public checksum database.
CGO_ENABLED=0 GOBIN=$PWD/build/bin go install -trimpath -ldflags="-s -w" \
    "github.com/restic/restic/cmd/restic@$restic_version"

if command -v nfpm >/dev/null; then
    nfpm=nfpm
else
    GOBIN=$PWD/build/bin go install "github.com/goreleaser/nfpm/v2/cmd/nfpm@$nfpm_version"
    nfpm=$PWD/build/bin/nfpm
fi
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
glibc=$(objdump -T "$target/release/trine" "$target/release/trine-runner" |
    grep -o 'GLIBC_[0-9.]*' | cut -d_ -f2 | sort -V | tail -1)

rm -rf build/stage build/packages
mkdir -p build/stage/apps build/packages
# The licences of restic and of all that is built into it have to come with it.
goroot=$(go env GOROOT)
{
    printf '== Go, which restic is built with\n\n'
    cat "$goroot/LICENSE"
    go version -m build/bin/restic | awk '$1 == "mod" || $1 == "dep" { print $2 "@" $3 }' |
        while read -r module; do
            dir=$(go mod download -json "$module" | sed -n 's/.*"Dir": "\(.*\)",/\1/p')
            printf '\n== %s\n\n' "$module"
            find "$dir" -maxdepth 1 -type f \( -iname 'licen[cs]e*' -o -iname 'copying*' -o -iname 'notice*' \) \
                -exec cat {} +
        done
} >build/stage/restic-licenses
# App files for the catalog, if the repository has any.
find apps -name '*.toml' -exec cp {} build/stage/apps/ \; 2>/dev/null || :
sed "s/@VERSION@/$version/; s/@GLIBC@/$glibc/; s|target/release|$target/release|" \
    packaging/nfpm.yaml >build/nfpm.yaml
"$nfpm" package --config build/nfpm.yaml --packager deb --target build/packages/trine-amd64.deb
"$nfpm" package --config build/nfpm.yaml --packager rpm --target build/packages/trine-x86_64.rpm
(cd build/packages && sha256sum trine-amd64.deb trine-x86_64.rpm >SHA256SUMS)
echo "Trine $version, for glibc $glibc and newer:"
ls -lh build/packages
