#!/bin/bash
set -euo pipefail
umask 077
mkdir -p versions
for key in mail reader;do
    dir="$PWD/versions/$key"
    mkdir -p "$dir"
    rustc --edition 2024 --target aarch64-unknown-linux-musl -O -C strip=symbols "opencode/$key/init.rs" -o "$dir/init"
    cp native/Cargo.lock "$dir"
    sed 's|../../../../libkrun-|../../../../../libkrun-|' native/Cargo.toml >"$dir/Cargo.toml"
    cp "opencode/$key/worker.rs" "$dir/"
    CARGO_TARGET_DIR="$PWD/../target" cargo build --offline --locked --release --manifest-path "$dir/Cargo.toml"
    cp ../target/release/trine-worker "$dir/worker"
done
for i in 3 4 5;do
    hash=$(awk -v id=$i '$1=="id"{p=($3==id)}p&&$1=="image_sha256"{gsub(/"/,"",$3);print $3}' /etc/trine/trine.toml)
    [[ "$hash" =~ ^[0-9a-f]{64}$ ]]
    old=/opt/trine/releases/$hash
    printf '%s  %s\n' "$hash" "$old/root.ext4" |sha256sum -c -
    d=versions/$i
    mkdir -p "$d"
    cp --sparse=always "$old"/{root.ext4,Image,profile} "$d/"
    chmod 600 "$d/root.ext4"
    key=mail; if test "$i" = 5;then key=reader;fi
    cp "versions/$key/worker" "$d/"
    printf 'rm /init\nwrite versions/%s/init /init\nset_inode_field /init mode 0100755\n' "$key" | debugfs -w -f - "$d/root.ext4" >/dev/null
    debugfs -R "dump /init $d/installed" "$d/root.ext4"
    cmp "$d/installed" "versions/$key/init"
    e2fsck -fn "$d/root.ext4" >/dev/null
done
sha256sum versions/{3,4,5}/{root.ext4,worker} oc/{root.ext4,worker} |tee verify/runtime.sha256
