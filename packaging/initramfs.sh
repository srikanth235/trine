#!/bin/bash
# Packs the guest program as the VM's first filesystem. Usage: packaging/initramfs.sh GUEST OUTPUT
set -euo pipefail
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
install -Dm755 "$1" "$work/init"
(cd "$work" && echo init | cpio -o -H newc --reproducible --owner=0:0 --quiet) >"$2"
