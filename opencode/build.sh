#!/bin/bash
set -euo pipefail
umask 077
cd oc
test ! -S /run/trine-vm-6/app.sock
echo '503b9673ef2d38ff0ac9253388b9eb51a239d7d11af2fc8388d9872e0a67bba2  opencode-linux-arm64.tar.gz' |sha256sum -c -
tar -xOzf opencode-linux-arm64.tar.gz opencode|cmp bin/opencode -
mkdir -p root/{etc/opencode,usr/bin,usr/lib/git-core,usr/share/git-core,etc/ssl/certs,dev,proc,tmp,sys,data,bin} state build
chmod 755 root root/{usr,usr/bin,usr/lib,usr/lib/git-core,usr/share,usr/share/git-core,etc,etc/ssl,etc/ssl/certs,bin}
libcopy(){
   ldd "$1"|awk '$2=="=>"{print $3} $1~/^\//{print $1}'|while read -r lib; do
      test -f "$lib"
      install -Dm755 "$lib" "root$lib"
   done
}
for bin in busybox bash git curl;do install -m755 "/usr/bin/$bin" root/usr/bin/; libcopy "/usr/bin/$bin";done
if test -x rgdir/usr/bin/rg;then install -m755 rgdir/usr/bin/rg root/usr/bin;libcopy rgdir/usr/bin/rg;fi
install -m755 bin/opencode root/usr/bin/opencode
libcopy bin/opencode
for lib in /lib/aarch64-linux-gnu/{libdl.so.2,libutil.so.1,libpthread.so.0,libm.so.6,libstdc++.so.6,libgcc_s.so.1,libz.so.1,libsqlite3.so.0};do install -Dm755 "$lib" "root$lib";done
ln -sf ../usr/bin/busybox root/bin/busybox
ln -sf ../usr/bin/bash root/bin/bash
for i in sh ls rm cp mv mkdir chmod chown touch grep sed cat ip tail head uname date sleep printf od tr sort uniq cut wc diff env which readlink find xargs tar gzip pwd id whoami du df basename dirname realpath tee awk ps true false;do ln -sf busybox "root/bin/$i";done
ln -sf /bin/sh root/usr/bin/sh
ln -sf /bin/env root/usr/bin/env
for i in git-remote-http git-remote-https;do install -m755 /usr/lib/git-core/$i root/usr/lib/git-core/;libcopy /usr/lib/git-core/$i;done
cp -a /usr/share/git-core/templates root/usr/share/git-core/
install -m644 /etc/ssl/certs/ca-certificates.crt root/etc/ssl/certs/
printf 'root:x:0:0:root:/:/bin/sh\ncoder:x:1000:1000:coder:/data/home:/bin/bash\n' >root/etc/passwd
printf 'root:x:0:\ncoder:x:1000:\n' >root/etc/group
printf '127.0.0.1 localhost\n' >root/etc/hosts
printf 'hosts: files dns\n' >root/etc/nsswitch.conf
chmod 644 root/etc/{passwd,group,hosts,nsswitch.conf}
find root -type d -exec chmod 755 {} +
cargo build --manifest-path ../opencode/Cargo.toml --release --offline --locked --target aarch64-unknown-linux-musl --target-dir build/init-target
install -m755 build/init-target/aarch64-unknown-linux-musl/release/trine-opencode-init root/init
chmod 755 root/init
cp ../native/Cargo.lock build/
sed 's|../../../../libkrun-|../../../../../libkrun-|' ../native/Cargo.toml >build/Cargo.toml
cp ../opencode/worker.rs build/
CARGO_TARGET_DIR="$PWD/../../target" cargo build --offline --locked --manifest-path build/Cargo.toml --release
cp ../../target/release/trine-worker worker
ln -sf ../Image Image
echo opencode >profile
truncate -s 480M next.ext4
mkfs.ext4 -qF -d root next.ext4
e2fsck -fn next.ext4 >/dev/null
mv next.ext4 root.ext4
if test ! -e state/data.ext4;then
    mkdir -p initial
    if test ! -e initial/auth;then openssl rand -hex 24 >initial/auth;fi
    truncate -s 2048M state/blank.ext4
    mkfs.ext4 -qF -d initial state/blank.ext4
    mv state/blank.ext4 state/data.ext4
fi
sha256sum Image root.ext4 worker root/usr/bin/opencode|tee ../verify/oc-hashes.txt
