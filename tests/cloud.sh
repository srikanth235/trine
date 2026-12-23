#!/bin/bash
# Like `tests/host.sh run`, on another system: a distribution's cloud image, with its own kernel and
# settings, SELinux too. Slower, and it needs mtools and dosfstools.
# Usage: tests/cloud.sh IMAGE DIR [SECS]
#
# IMAGE is a qcow2 file, which stays as it is. DIR becomes /share, and /share/run runs as root once
# the system is up. `HOST_MEMORY` sets MiB (4096). Works with Debian 12, Ubuntu 22.04 and Fedora 45.
#
# Older kernels, like those of Debian 12 and Ubuntu 22.04, don't trust the emulator's clocks unless
# they are told to. For those, `HOST_BOOT` is a folder with the image's own `vmlinuz` and `initrd`.
# To get them, turn the image into a plain disk with `qemu-img convert -O raw`, cut out the first
# partition with `dd`, and take the two from its /boot with `debugfs -R "dump FROM TO"`.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
size=$(du -sm --apparent-size "$2" | cut -f1)
truncate -s $((size + size / 4 + 32))M "$work/share"
mke2fs -q -F -t ext4 -L trine-share -d "$2" "$work/share"
# cloud-init runs a script that it finds on a disk with this name.
truncate -s 8M "$work/seed"
mkfs.vfat -n CIDATA "$work/seed" >/dev/null
mcopy -i "$work/seed" "$here/host/start" ::user-data
echo "instance-id: $RANDOM" | mcopy -i "$work/seed" - ::meta-data
boot=()
if [ -n "${HOST_BOOT:-}" ]; then
    boot=(-kernel "$HOST_BOOT/vmlinuz" -initrd "$HOST_BOOT/initrd"
        -append "root=/dev/vda1 ro console=ttyS0 tsc=reliable")
fi
code=again
while [ "$code" = again ]; do
    # A new disk each time, since cloud-init runs the script only once on a system. The system grows
    # into the bigger disk by itself.
    qemu-img create -q -f qcow2 -F qcow2 -b "$(realpath "$1")" "$work/system" 24G
    timeout "${3:-1200}" qemu-system-x86_64 -M q35 -accel tcg,thread=multi \
        -cpu EPYC-v1 -smp 3 -m "${HOST_MEMORY:-4096}" "${boot[@]}" \
        -drive "file=$work/system,format=qcow2,if=virtio" \
        -drive "file=$work/share,format=raw,if=virtio" \
        -drive "file=$work/seed,format=raw,if=virtio" \
        -nic user,model=virtio-net-pci -device virtio-rng-pci \
        -display none -serial stdio -no-reboot \
        </dev/null 2> >(grep -v "TCG doesn't support" >&2) | tee "$work/log" || :
    code=$(tr -d '\r' <"$work/log" | sed -n 's/^test ended with //p' | tail -1)
done
if [ -z "$code" ]; then echo "The host didn't finish in time." >&2; fi
exit "${code:-124}"
