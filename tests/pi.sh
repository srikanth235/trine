#!/bin/bash
# Like `tests/host.sh run`, on an emulated Raspberry Pi with the real Raspberry Pi OS. Very slow.
# Usage: tests/pi.sh IMAGE DIR [SECS]
#
# IMAGE is a Raspberry Pi OS Lite (64-bit) as a plain file, so unpack the .xz. It stays as it is. DIR
# becomes /share, and /share/run runs as root once the system is up.
#
#   PI=4   a Raspberry Pi 4 with 2 GB, which starts the image's own kernel. Needs QEMU 9 or newer;
#          `QEMU` is the program, if it isn't in the PATH.
#   PI=5   QEMU can't emulate that one. This is a computer with the same processor, the same way of
#          handling interrupts and the same page size, that starts a kernel of ours.
#
# Neither has a network. `PI_OPTIONS=ignore_loglevel` shows what the kernel says.
# Needs mtools, fdisk and e2fsprogs, device-tree-compiler, and for PI=5 gcc-aarch64-linux-gnu.
set -euo pipefail
cd "$(dirname "$0")/.."
image=$1 dir=$2 pi=${PI:-4}
kernel=build/aarch64/host/vmlinux
if [ "$pi" = 5 ] && [ ! -f "$kernel" ]; then
    MACHINE=aarch64 kernel/build.sh "$kernel" "$PWD"/tests/host/config{,-aarch64}
fi
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# The image has two partitions: what the board starts from, and the system.
part() { sfdisk --json "$image" | python3 -c "import json,sys; p = json.load(sys.stdin)['partitiontable']['partitions'][$1]; print(p['start'], p['size'])"; }
read -r boot_at _ < <(part 0)
read -r root_at root_size < <(part 1)
dd if="$image" of="$work/root" bs=1M iflag=skip_bytes,count_bytes conv=sparse status=none \
    skip=$((root_at * 512)) count=$((root_size * 512))
# With room for Trine, and without what the board does the first time only, such as asking for a user.
truncate -s 12G "$work/root"
e2fsck -fp "$work/root" >/dev/null || [ $? = 1 ]
resize2fs "$work/root" >/dev/null 2>&1
units=/etc/systemd/system
{
    echo "write tests/host/start /usr/local/sbin/start-test"
    echo "sif /usr/local/sbin/start-test mode 0100755"
    echo "write tests/host/start.service $units/start-test.service"
    echo "symlink $units/multi-user.target.wants/start-test.service ../start-test.service"
    echo "write /dev/null /etc/cloud/cloud-init.disabled"
    for unit in userconfig rpi-resize regenerate_ssh_host_keys; do
        echo "symlink $units/$unit.service /dev/null"
    done
    # It has no card, so what the board starts from isn't there. Our kernel has no compressed memory to
    # swap to, and the system would wait for it.
    if [ "$pi" = 5 ]; then
        echo "rm /etc/fstab"
        echo "symlink $units/dev-zram0.swap /dev/null"
    fi
} | debugfs -w -f - "$work/root" >"$work/said" 2>&1
size=$(du -sm --apparent-size "$dir" | cut -f1)
truncate -s $((size + size / 4 + 32))M "$work/share"
mke2fs -q -F -t ext4 -L trine-share -d "$dir" "$work/share"

quiet="rw rootfstype=ext4 rootwait panic=-1 quiet systemd.show_status=0"
if [ "$pi" = 4 ]; then
    mcopy -n -i "$image@@$((boot_at * 512))" ::kernel8.img ::bcm2711-rpi-4-b.dtb "$work/"
    # Bluetooth would take the port that is the console here.
    board=$work/bcm2711-rpi-4-b.dtb
    fdtput -r "$board" /soc/serial@7e201000/bluetooth
    # QEMU forgets to tell of the second GB, and takes out what is called "memory".
    fdtput -c "$board" /ram@40000000
    fdtput -t s "$board" /ram@40000000 device_type memory
    fdtput -t x "$board" /ram@40000000 reg 0 40000000 40000000
    # One card, whose size has to be a power of two.
    card=$work/card
    dd if="$image" of="$card" bs=1M iflag=count_bytes count=$((root_at * 512)) conv=sparse status=none
    root_size=$((12 * 2097152)) share_at=$((root_at + 12 * 2097152))
    dd if="$work/root" of="$card" bs=1M oflag=seek_bytes seek=$((root_at * 512)) conv=sparse,notrunc status=none
    dd if="$work/share" of="$card" bs=1M oflag=seek_bytes seek=$((share_at * 512)) conv=sparse,notrunc status=none
    truncate -s 16G "$card"
    rm "$work/root" "$work/share"
    echo "size=$root_size" | sfdisk -q --no-reread -N 2 "$card"
    echo "start=$share_at, type=83" | sfdisk -q --no-reread --wipe never --wipe-partitions never --append "$card"
    computer=(-M raspi4b -kernel "$work/kernel8.img" -dtb "$board"
        -drive "file=$card,format=raw,if=sd")
    # The board's firmware turns memory limits off too. QEMU ends when the watchdog is turned on.
    options="console=ttyAMA1 root=/dev/mmcblk1p2 cgroup_disable=memory systemd.watchdog_sec=0 $quiet ${PI_OPTIONS:-}"
else
    machine=(-M "virt,virtualization=on,gic-version=2" -cpu cortex-a76 -smp 4 -m "${HOST_MEMORY:-4096}" -nic none)
    # A Pi's interrupt controller has less than one of its pages for guests, so its kernel can't hand
    # that to them as it is, and stands in between.
    board=$work/board
    "${QEMU:-qemu-system-aarch64}" "${machine[@]}" -M "dumpdtb=$board" -display none 2>/dev/null
    fdtput -t x "$board" /intc@8000000 reg 0 8000000 0 10000 0 8010000 0 10000 0 8030000 0 10000 0 8040000 0 2000
    computer=("${machine[@]}" -kernel "$kernel" -dtb "$board" -device virtio-rng-device
        # The last one is /dev/vda.
        -drive "id=s,file=$work/share,format=raw,if=none" -device virtio-blk-device,drive=s
        -drive "id=d,file=$work/root,format=raw,if=none" -device virtio-blk-device,drive=d)
    options="console=ttyAMA0 root=/dev/vda $quiet ${PI_OPTIONS:-}"
fi
timeout "${3:-1800}" "${QEMU:-qemu-system-aarch64}" "${computer[@]}" -accel tcg,thread=multi \
    -append "$options" -display none -serial stdio -no-reboot </dev/null | tee "$work/log" || :
code=$(tr -d '\r' <"$work/log" | sed -n 's/^test ended with //p' | tail -1)
if [ -z "$code" ]; then echo "The Pi didn't finish in time." >&2; fi
exit "${code:-124}"
