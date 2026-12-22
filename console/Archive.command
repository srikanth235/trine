#!/bin/bash
set -euo pipefail
umask 077
host=pi@raspberrypi4.local
opts=(-o ForwardAgent=no -o StrictHostKeyChecking=yes)
if [[ "${1:-}" != "--batch" ]]; then ssh -t "${opts[@]}" "$host" 'sudo -v'; fi
dest="$HOME/Library/Application Support/Trine/Restic"
mkdir -p "$dest"
out="$dest/$(date -u +%Y%m%dT%H%M%SZ).tar"
test ! -e "$out"
test ! -e "$out.part"
ssh "${opts[@]}" "$host" 'sudo -n flock -n /var/lib/trine-control/operations.lock /bin/sh -ec "test -f /var/lib/trine-backups/restic/config && /opt/trine/restic --no-cache -p /etc/trine/restic.password -r /var/lib/trine-backups/restic check --read-data >&2 && tar -C /var/lib/trine-backups -cf - restic"' > "$out.part"
tar -tf "$out.part" | grep -x restic/config >/dev/null
mv "$out.part" "$out"
cd "$dest"
shasum -a 256 "$(basename "$out")" > "$out.sha256"
shasum -a 256 -c "$out.sha256"
echo "Encrypted repository archived in $dest"

