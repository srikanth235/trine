#!/bin/bash
# An emulated Linux host with working KVM, for machines that have none. It is slow but real: Ubuntu
# with systemd, running our actual runner and guests.
#
#   tests/host.sh build            make build/host once (needs root, debootstrap and QEMU)
#   tests/host.sh run DIR [SECS]   copy DIR to /share and run /share/run as root; its exit code is ours
#
# /share/run starts after systemd has booted. The host's disk is fresh each time. `HOST_NET=1` adds
# a network card, `HOST_MEMORY` sets MiB (3072). For a machine that lives on: `HOST_DISK=FILE` keeps
# the system's disk in FILE, `HOST_DISK2=FILE` adds a second disk that is kept, /dev/vdc, and
# `HOST_PIDFILE=FILE` says which process to kill for a power cut.
#
# `HERE=1` runs it on this machine itself instead. tests/host/here says what that means.
set -euo pipefail
cd "$(dirname "$0")/.."
host=build/host
root=$host/root
case "${1:-}" in
build)
    mkdir -p "$host"
    if [ ! -f "$host/vmlinux" ]; then
        PATCH=$PWD/tests/host/kvm.patch kernel/build.sh "$host/vmlinux" "$PWD"/tests/host/config{,-x86_64}
    fi
    if [ ! -d "$root" ]; then
        debootstrap --components=main,universe --variant=minbase \
            --include=systemd,systemd-sysv,dbus,udev,openssh-client,python3-minimal,libpython3-stdlib,e2fsprogs,squashfs-tools,restic,curl,ca-certificates,iproute2,acl,libnss-myhostname \
            noble "$root.part" http://archive.ubuntu.com/ubuntu
        mv "$root.part" "$root"
    fi
    install -m755 tests/host/start "$root/usr/local/sbin/start-test"
    install -m644 tests/host/start.service "$root/etc/systemd/system/start-test.service"
    ln -sf ../start-test.service "$root/etc/systemd/system/multi-user.target.wants/start-test.service"
    ln -sf /dev/null "$root/etc/systemd/system/serial-getty@ttyS0.service"
    echo host >"$root/etc/hostname"
    rm -f "$root/etc/resolv.conf"
    echo nameserver 10.0.2.3 >"$root/etc/resolv.conf"
    # Sparse, and big enough for the biggest apps.
    truncate -s 24G "$root.img"
    mke2fs -q -F -t ext4 -d "$root" "$root.img"
    ;;
run)
    if [ -n "${HERE:-}" ]; then exec tests/host/here "${@:2}"; fi
    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT
    size=$(du -sm --apparent-size "$2" | cut -f1)
    truncate -s $((size + size / 4 + 32))M "$work/share"
    mke2fs -q -F -t ext4 -L trine-share -d "$2" "$work/share"
    net=()
    ip=
    if [ -n "${HOST_NET:-}" ]; then
        net=(-netdev user,id=n -device virtio-net-device,netdev=n)
        ip=ip=dhcp
    fi
    disk="file=$root.img,snapshot=on"
    if [ -n "${HOST_DISK:-}" ]; then
        [ -f "$HOST_DISK" ] || cp --sparse=always "$root.img" "$HOST_DISK"
        disk="file=$HOST_DISK"
    fi
    more=()
    if [ -n "${HOST_DISK2:-}" ]; then
        if [ ! -f "$HOST_DISK2" ]; then
            truncate -s 2G "$HOST_DISK2"
            mke2fs -q -F -t ext4 "$HOST_DISK2"
        fi
        more=(-drive "id=e,file=$HOST_DISK2,format=raw,if=none" -device virtio-blk-device,drive=e)
    fi
    if [ -n "${HOST_PIDFILE:-}" ]; then more+=(-pidfile "$HOST_PIDFILE"); fi
    code=again
    while [ "$code" = again ]; do
        # Other CPU types, and nested paging, make KVM guests hang or stop in QEMU's emulation.
        timeout "${3:-100}" qemu-system-x86_64 -M microvm,acpi=off,pit=on,pic=on,rtc=on -accel tcg,thread=multi \
            -cpu EPYC-v1 -smp 3 -m "${HOST_MEMORY:-3072}" -kernel "$host/vmlinux" \
            -append "console=ttyS0 root=/dev/vda rw panic=-1 reboot=t quiet systemd.show_status=0 $ip kvm_amd.npt=0 tsc=reliable" \
            -drive "id=d,$disk,format=raw,if=none" -device virtio-blk-device,drive=d \
            -drive "id=s,file=$work/share,format=raw,if=none" -device virtio-blk-device,drive=s \
            "${more[@]}" "${net[@]}" -device virtio-rng-device -nodefaults -no-user-config -nographic -serial stdio -no-reboot \
            </dev/null 2> >(grep -v "TCG doesn't support" >&2) | tee "$work/log" || :
        code=$(tr -d '\r' <"$work/log" | sed -n 's/^test ended with //p' | tail -1)
    done
    if [ -z "$code" ]; then echo "The host didn't finish in time." >&2; fi
    exit "${code:-124}"
    ;;
*)
    sed -n '2,13p' "$0"
    exit 2
    ;;
esac
