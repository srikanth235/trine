#!/bin/bash
set -euo pipefail
umask 077
cd "$(dirname "$0")"
if [[ $# -eq 0 ]]; then
  read -r -p "Zola VM number from Apps (2 for Preview, 1 for Whitefield blog) > " slot
else
  slot="$1"
fi
if ! [[ "$slot" =~ ^([12789]|1[0-6])$ ]]; then echo 'Choose a Zola VM from Apps.' >&2; exit 2; fi
source_dir="${2:-../site}"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/content" "$work/templates"
cp "$source_dir/zola.toml" "$work/"
cp "$source_dir/index.html" "$work/templates/"
for path in "$source_dir"/*.md; do
  [[ "${path##*/}" =~ ^[a-zA-Z0-9_-]+\.md$ && -f "$path" ]] || exit 2
  cp "$path" "$work/content/"
done
opts=(-o StrictHostKeyChecking=yes -o ForwardAgent=no -o ConnectTimeout=12 -S "$HOME/.ssh/trine-4176.sock")
remote=pi@raspberrypi4.local
COPYFILE_DISABLE=1 tar -C "$work" -cf - zola.toml content templates |
  ssh "${opts[@]}" "$remote" 'set -eu
    umask 077
    work=$(mktemp -d)
    trap "rm -rf -- \"$work\"" EXIT
    tar -xf - --no-same-owner --no-same-permissions -C "$work"
    timeout 60 /home/pi/trine-lab/boot.haky9r/native/zola --root "$work" build >&2
    cat "$work/public/index.html"' >"$work/page"
ssh "${opts[@]}" -t "$remote" 'sudo -v'
ssh "${opts[@]}" "$remote" "sudo -n /opt/trine/trine-publish $slot" <"$work/page"
