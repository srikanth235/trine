#!/bin/bash
# A box whose disk stays: a proper reboot, then power cuts while an app writes, while a change is
# applied, and while a backup runs. After each, the apps come back, the record is true and the next
# change works. Slow: about 15 minutes. Needs what tests/machine.sh says.
# Usage: tests/reboot.sh [FIRST]    FIRST is the number of the boot to go on from, in REBOOT_DIR.
# Each run leaves a folder in build/apps.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p build/apps
dir=${REBOOT_DIR:-$(mktemp -d "$PWD/build/apps/reboot.XXXXXX")}
. tests/machine.sh
export HOST_DISK2="$dir/other.img"
from=${1:-1}
echo "in $dir"

# Each boot begins the same.
head_of() {
    cat <<'R'
#!/bin/bash
. /share/box.sh
. /share/apps.sh
# What has to be true of the box however it went down.
sound() {
    all_healthy
    echo "healthy again $(cut -d' ' -f1 /proc/uptime) s after boot"
    trine status
    sign_in
    for one in ledger:rows web:ticks; do
        counted "${one%:*}" "${one#*:}" >/dev/null
    done
    curl -fsS -H "Host: web.localhost:7474" http://127.0.0.1:7474/note.txt | grep -qx "typed by the owner"
    . /root/marks
    local rows ticks
    rows=$(count ledger rows)
    ticks=$(count web ticks)
    echo "rows $ROWS -> $rows, ticks $TICKS -> $ticks"
    test "$rows" -ge "$ROWS"
    test "$ticks" -ge "$TICKS"
}
mark() {
    printf 'ROWS=%s\nTICKS=%s\n' "$(counted ledger rows)" "$(counted web ticks)" >/root/marks
    sync
}
memory() { trine app web --json | json 'j["file"]' | sed -n 's/^memory = "\(.*\)"/\1/p'; }
# The owner gives web this much memory. An agent may only make a few changes in an hour.
ask_memory() {
    images
    sign_in
    ask "$(python3 -c '
import json, re, sys
file = re.sub("(?m)^memory = .*", f"memory = \"{sys.argv[1]}\"", open("web.toml").read())
print(json.dumps({"op": "propose", "action": {"do": "apply", "file": file}, "reason": "More room"}))' "$1")" |
        json 'j["id"]'
}
change_works() {
    local id
    id=$(ask_memory "$1")
    follow trine wait "$id" >wait.out || { cat wait.out; false; }
    test "$(memory)" = "$1"
    echo "the next change worked: memory $1"
}
# Says CUT NOW and where the change is when it has got to this step, and waits for the end.
cut_at() {
    local id=$1 text=$2 said
    for _ in $(seq 600); do
        said=$(ask "{\"op\":\"change\",\"id\":$id}")
        if echo "$said" | grep -qF "$text"; then
            echo "$said" | json '"CUT NOW change=%d at \"%s\", %s" % (j["id"], j["steps"][-1]["text"], j["state"])'
            sleep 600
        fi
        test "$(echo "$said" | json 'j["state"]')" = running || { echo "$said"; false; }
        sleep 0.05
    done
    false
}
# After a cut in a change: it is done or it was put back, and the app is what the record says.
settled() {
    local id=$1 new=$2 old=$3 state
    for _ in $(seq 150); do
        state=$(change_state "$id")
        [ "$state" = running ] || break
        sleep 2
    done
    steps "$id"
    echo "change $id ended as $state, memory is $(memory)"
    case $state in
    done) test "$(memory)" = "$new" ;;
    rolled_back) test "$(memory)" = "$old" ;;
    *) false ;;
    esac
    # And the machine has what the record says.
    all_healthy
    test "$(systemctl show -p MemoryMax --value trine-app@web)" -gt 0
    grep -q . /run/systemd/system/trine-app@web.service.d/app.conf
    cat /run/systemd/system/trine-app@web.service.d/app.conf
}
R
}
phase() {
    { head_of; cat; } >"$dir/$1.sh"
}

phase 1-install <<'R'
mkdir -p /mnt/backup
echo '/dev/vdc /mnt/backup ext4 nofail 0 2' >>/etc/fstab
mount /mnt/backup
new_box
step "two apps, one with a writer that waits for its database"
install_app ledger.toml
install_app web.toml "$note"
all_healthy
mark
sleep 5
mark
cat /root/marks
step "reboot"
echo "test ended with 0"
systemctl reboot
sleep 600
R
phase 2-after-reboot <<'R'
step "after a proper reboot"
sound
journalctl -b -1 --no-pager --quiet -o short-monotonic | grep -E 'Stopp(ing|ed) Trine|trine-app@|Failed' | tail -20 || :
printf '[backup]\nto = "/mnt/backup/trine"\n' >>/etc/trine/config.toml
step "power cut while the apps write"
mark
sleep 3
echo "CUT NOW rows=$(count ledger rows) ticks=$(count web ticks)"
sleep 600
R
phase 3-after-writing <<'R'
step "after a cut while writing"
sound
change_works 160M
mark
step "power cut while a change copies the disk"
id=$(ask_memory 192M)
echo "$id" >/root/cut-change
sync
cut_at "$id" "Copying its data."
R
phase 4-after-copy <<'R'
step "after a cut while a change copied the disk"
settled "$(cat /root/cut-change)" 192M 160M
sound
ls -l /var/lib/trine/copies/web/
change_works 224M
mark
step "power cut while a change is checked"
id=$(ask_memory 256M)
echo "$id" >/root/cut-change
sync
cut_at "$id" "Checking that it works."
R
phase 5-after-check <<'R'
step "after a cut while a change was checked"
settled "$(cat /root/cut-change)" 256M 224M
sound
change_works 288M
step "a backup, then a power cut in the next one while it sends"
follow trine backup --why "A first one" >backup.out || { cat backup.out; false; }
mark
id=$(ask '{"op":"propose","action":{"do":"backup"},"reason":"Cut this one"}' | json 'j["id"]')
echo "$id" >/root/cut-change
sync
cut_at "$id" "Sending web to the backup"
R
phase 6-after-backup <<'R'
step "after a cut while a backup sent"
sound
id=$(cat /root/cut-change)
for _ in $(seq 60); do [ "$(change_state "$id")" = running ] || break; sleep 2; done
steps "$id"
test "$(change_state "$id")" = failed
ls -l /var/lib/trine/copies/*/
step "the next backup works, and the backup is sound"
sign_in
follow_id=$(ask '{"op":"propose","action":{"do":"backup"},"reason":"Again"}' | json 'j["id"]')
follow trine wait "$follow_id" >backup.out || { cat backup.out; false; }
steps "$follow_id"
sign_in
ask '{"op":"propose","action":{"do":"show_backup_password"},"reason":"To check it"}' | json 'j["told"]' >/root/backup-password
RESTIC_PASSWORD_FILE=/root/backup-password /usr/lib/trine/restic -r /mnt/backup/trine --no-cache check --read-data
change_works 320M
echo "test ended with 0"
R

[ "$from" -gt 1 ] || boot 1-install "$dir/1-install.sh"
[ "$from" -gt 2 ] || boot_and_cut 2-after-reboot "$dir/2-after-reboot.sh"
[ "$from" -gt 3 ] || boot_and_cut 3-after-writing "$dir/3-after-writing.sh"
[ "$from" -gt 4 ] || boot_and_cut 4-after-copy "$dir/4-after-copy.sh"
[ "$from" -gt 5 ] || boot_and_cut 5-after-check "$dir/5-after-check.sh"
boot 6-after-backup "$dir/6-after-backup.sh"
echo "all of it worked"
