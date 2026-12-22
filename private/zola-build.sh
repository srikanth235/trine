#!/bin/bash
set -euo pipefail
umask 077
cd "$(dirname "$0")"
mkdir -p site/public
cp ../../native/site/public/index.html site/public/
export CARGO_HOME="$PWD/../../cargo" RUSTUP_HOME="$PWD/../../rustup" PATH="$PWD/../../cargo/bin:$PATH"
rustc --edition=2024 --target aarch64-unknown-linux-musl -C opt-level=s -C strip=symbols -C panic=abort zola.rs -o zola-init
chmod 755 zola-init
cp /opt/trine/bundle/root.ext4 blog.ext4
chmod 600 blog.ext4
printf 'rm /init\nwrite zola-init /init\nset_inode_field /init mode 0100755\nset_inode_field /init uid 0\nset_inode_field /init gid 0\n' | /usr/sbin/debugfs -w blog.ext4 >/dev/null
/usr/sbin/e2fsck -fn blog.ext4 >/dev/null
sha256sum zola-init blog.ext4
