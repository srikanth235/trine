#!/bin/bash
# Folders that apps share, in real VMs. One app writes, as a user that isn't root, and another only reads.
# The folder gets more room while both use it. A drive with films is pulled out and comes back. What was
# deleted comes back from the backup, an undo closes a folder again, and all of it is there after a reboot.
# Needs what tests/machine.sh says.
# Usage: tests/folders.sh [2]    2 goes on with the reboot, in FOLDERS_DIR.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p build/apps
dir=${FOLDERS_DIR:-$(mktemp -d "$PWD/build/apps/folders.XXXXXX")}
. tests/machine.sh
export HOST_DISK2="$dir/other.img"
echo "in $dir"

cat >"$dir/head.sh" <<'R'
#!/bin/bash
. /share/box.sh
. /share/apps.sh
made=/var/lib/trine/folders/made/data/files
page() { curl -fsS -H "Host: shower.localhost:7474" "http://127.0.0.1:7474/$1"; }
# Until a page has this text, or none has it any more.
shows() {
    for _ in $(seq 90); do
        if page "$1" 2>/dev/null | grep -q "$2"; then return; fi
        sleep 2
    done
    page "$1" || :
    return 1
}
folder() { trine status --json | json "next(f for f in j['folders'] if f['name'] == 'folder:made')$1"; }
R
{
    cat "$dir/head.sh"
    cat <<'R'
# What the owner of the drive put on it, on another computer.
mount /dev/vdc /mnt
mkdir /mnt/Films
echo "a film" >/mnt/Films/one.txt
chown -R 1000:1000 /mnt/Films
chmod 700 /mnt/Films
chmod 600 /mnt/Films/one.txt
umount /mnt
new_box
drive=$(trine drives --json | json 'next(d["id"] for d in j["drives"] if d["backup_to"])')
cat >maker.toml <<T
name = "maker"
title = "Maker"
about = "Writes into a shared folder."
memory = "128M"
disk = "64M"
[folders]
made = { size = "64M", write = true }
[services.maker]
image = "$nginx"
command = ["su", "-s", "/bin/sh", "nginx", "-c", "umask 077; mkdir -p /made/day; echo kept >/made/day/note; while :; do date +%s >/made/day/new; mv /made/day/new /made/day/now; echo made \$(df -m /made | awk 'END { print \$2 }'); sleep 1; done"]
folders = { "/made" = "made" }
T
cat >shower.toml <<T
name = "shower"
title = "Shower"
about = "Shows what is in the folders."
memory = "128M"
disk = "64M"
[web]
port = 80
[folders]
made = { size = "64M" }
[services.web]
image = "$nginx"
command = ["sh", "-c", "touch /usr/share/nginx/html/made/mine && echo WROTE; exec nginx -g 'daemon off;'"]
ready = 80
scratch = ["/var/cache/nginx"]
folders = { "/usr/share/nginx/html/made" = "made" }
T
python3 - "$drive" <<'P'
import sys
text = open("shower.toml").read()
text = text.replace('[services.web]', f'films = {{ from = "drive:{sys.argv[1]}/Films" }}\n[services.web]', 1)
open("films.toml", "w").write(text.replace('= "made" }', '= "made", "/usr/share/nginx/html/films" = "films" }'))
P

step "one app writes and another reads"
install_app maker.toml
install_app shower.toml
all_healthy
# Both files are closed to everyone but their owner, if it were up to the one that writes.
shows made/day/note kept
trine logs shower >shower.out
no grep WROTE shower.out
grep -i "read-only" shower.out
ls -ln "$made" "$made/day"

step "more room while both use it"
sed -i 's/made = { size = "64M"/made = { size = "256M"/' maker.toml
install_app maker.toml
test "$(folder '["size_mib"]')" = 256
test "$(counted maker made)" -gt 150
df -m "$made"
shows made/day/note kept

step "a folder of a drive"
install_app films.toml
shows films/one.txt "a film"

step "what was deleted comes back from the backup"
back_up_to "drive:$drive"
steps "$(newest)"
rm "$made/day/note"
was=$(cat "$made/day/now")
no page made/day/note
follow trine restore "folder:made" "$(folder '["copies"][0]["id"]')/day" --why "For the test"
steps "$(newest)"
shows made/day/note kept
test "$(cat "$made/day/now")" -ge "$was"

step "the drive is pulled out and comes back"
virtio=$(basename "$(readlink -f /sys/block/vdc/device)")
echo "$virtio" >/sys/bus/virtio/drivers/virtio_blk/unbind
for _ in $(seq 60); do health | grep -q "shower=healthy" || break; sleep 2; done
health | no grep "shower=healthy"
health | grep "maker=healthy"
sleep 20
trine status
trine status | grep "isn't plugged in"
echo "$virtio" >/sys/bus/virtio/drivers/virtio_blk/bind
all_healthy 300
shows films/one.txt "a film"

step "an undo closes the folder again"
id=$(trine changes shower --limit 1 --json | json 'j["changes"][0]["id"]')
follow trine undo "$id" --why "For the test"
all_healthy
no page films/one.txt
shows made/day/note kept
sync
echo "test ended with 0"
systemctl reboot
sleep 600
R
} >"$dir/1.sh"
{
    cat "$dir/head.sh"
    cat <<'R'
step "after a reboot"
all_healthy
shows made/day/note kept
test "$(folder '["size_mib"]')" = 256
test "$(stat -c %d "$made")" != "$(stat -c %d /var/lib/trine/folders/made)"

step "the folder stays when its apps go, until the owner erases it"
for app in maker shower; do
    follow trine remove "$app" --why "For the test"
    follow trine erase "$app" --why "For the test"
done
cat "$made/day/note"
follow trine erase folder:made --backup --why "For the test"
test ! -e /var/lib/trine/folders/made
no systemctl is-active trine-folder@made
trine status
echo "test ended with 0"
R
} >"$dir/2.sh"

[ "${1:-1}" = 2 ] || boot 1-folders "$dir/1.sh" 2400
boot 2-after-reboot "$dir/2.sh" 1200
echo "all of it worked"
