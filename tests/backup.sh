#!/bin/bash
# Backups to a drive that nobody mounted, a rest-server and over sftp, with a wrong password, a full disk and a
# server that goes away halfway. Then a new box with only the backup and its password gets every
# app back. rest-server and sshd run here, outside the emulated box, on 127.0.0.1 only.
# Needs what tests/machine.sh says, and Go, sshd and openssl.
# Usage: tests/backup.sh [PLACE...]    PLACE is where the new box restores from: rest, sftp, disk.
set -euo pipefail
cd "$(dirname "$0")/.."
dir=$PWD/build/apps/backup
places=${*:-rest sftp disk}
rm -rf "$dir"
mkdir -p "$dir/server" "$dir/ssh" "$dir/rest"
. tests/machine.sh
export HOST_DISK2="$dir/other.img" HOST_NET=1
[ -x build/bin/rest-server ] ||
    GOBIN=$PWD/build/bin go install github.com/restic/rest-server/cmd/rest-server@v0.14.0

rest_port=8765 ssh_port=2765
printf 'box:{SHA}%s\n' "$(printf 'a rest password' | openssl dgst -binary -sha1 | base64)" \
    >"$dir/server/htpasswd"
start_rest() {
    build/bin/rest-server --listen "127.0.0.1:$rest_port" --path "$dir/rest" \
        --htpasswd-file "$dir/server/htpasswd" >>"$dir/logs/rest-server.log" 2>&1 &
    rest=$!
}
ssh-keygen -q -t ed25519 -N '' -f "$dir/ssh/host"
ssh-keygen -q -t ed25519 -N '' -f "$dir/share/id_ed25519"
cp "$dir/share/id_ed25519.pub" "$dir/server/authorized_keys"
echo "[10.0.2.2]:$ssh_port $(cut -d' ' -f1,2 "$dir/ssh/host.pub")" >"$dir/share/known_hosts"
mkdir -p /run/sshd "$dir/sftp"
/usr/sbin/sshd -D -e -f /dev/null -o ListenAddress=127.0.0.1 -o Port=$ssh_port \
    -o HostKey="$dir/ssh/host" -o AuthorizedKeysFile="$dir/server/authorized_keys" \
    -o StrictModes=no -o PasswordAuthentication=no -o PidFile="$dir/server/sshd.pid" \
    -o 'Subsystem=sftp internal-sftp' >"$dir/logs/sshd.log" 2>&1 &
sshd=$!
start_rest
trap 'kill "$sshd" "$rest" 2>/dev/null || :' EXIT
cat >"$dir/share/places.sh" <<T
rest_to=rest:http://10.0.2.2:$rest_port/trine
sftp_to=sftp://root@10.0.2.2:$ssh_port/$dir/sftp/trine
T

cat >"$dir/guest.sh" <<'R'
. /share/box.sh
. /share/apps.sh
. /share/places.sh
# What a box needs to reach the three places. Trine opens the drive by itself.
reach() {
    disk_to=$(trine drives --json | json 'next(d["backup_to"] for d in j["drives"] if d["backup_to"])')
    drive=/var/lib/trine/drives/${disk_to#drive:}
    test ! -e "$drive"
    mkdir -p /root/.ssh
    install -m600 id_ed25519 /root/.ssh/id_ed25519
    install -m644 known_hosts /root/.ssh/known_hosts
}
owner() { ask "{\"op\":\"propose\",\"action\":$1,\"reason\":\"For the test\"}"; }
# What the owner types to open the rest-server.
keys='{"server_user":"box","server_password":"a rest password"}'
place() {
    case $1 in
    rest:*) back_up_to "$1" "$keys" ;;
    *) back_up_to "$1" ;;
    esac
}
# A place that Trine turns down for this reason. Backups go on where they went.
refused() {
    local before
    before=$(goes_to)
    no place "$1" >refused.out
    grep "$2" refused.out
    test "$(goes_to)" = "$before"
}
goes_to() { trine status --json | json 'j["backup"]["to"]'; }
ended() {
    local state
    for _ in $(seq 600); do
        state=$(change_state "$1")
        [ "$state" = running ] || break
        sleep 1
    done
    steps "$1"
    echo "change $1: $state"
}
# Backs up and says whether that ended as expected: done, or failed.
backup() {
    local id
    sign_in
    id=$(owner '{"do":"backup"}' | json 'j["id"]')
    ended "$id" >backup.out
    cat backup.out
    grep -q "change $id: $1" backup.out
}
secret() {
    sign_in
    owner "{\"do\":\"show_secret\",\"app\":\"$1\",\"secret\":\"$2\"}" | json 'j["told"]["text"]'
}
R

cat >"$dir/first.sh" <<'R'
#!/bin/bash
. /share/guest.sh
new_box
reach
install_app ledger.toml
install_app web.toml "$note"
all_healthy
counted ledger rows >/dev/null
counted web ticks >/dev/null

step "to a drive"
place "$disk_to"
mountpoint "$drive"
steps "$(newest)"
step "a drive that was pulled out and plugged in again"
umount -l "$drive"
backup done
mountpoint "$drive"

step "a password that doesn't open what is there"
echo "another password" >/root/other
/usr/lib/trine/restic -r "$drive/foreign" --password-file /root/other --no-cache -q init
refused "$drive/foreign" "password doesn't open"
all_healthy

step "a disk that is too small"
mkdir -p /mnt/full
mount -t tmpfs -o size=30M tmpfs /mnt/full
refused /mnt/full/trine "has 30 MiB free"
umount /mnt/full

step "a drive that filled up"
fallocate -l "$(($(df --output=avail -B1M "$drive" | tail -1) - 300))M" "$drive/films"
backup failed
# No app is stopped for a backup that has no room.
no grep "Stopping\|Copying" backup.out
trine status | grep "Backups can't go to the drive"
all_healthy
ls -l /var/lib/trine/copies/*/
rm "$drive/films"
backup done

step "a server that goes away halfway"
# The very first one there, which begins by itself and has everything to send.
fixture_secrets=$keys follow trine backup-to "$rest_to" --why "For the test"
for _ in $(seq 60); do
    id=$(trine changes --limit 1 --json | json '"".join(str(c["id"]) for c in j["changes"] if c["action"]["do"] == "backup")')
    [ -z "$id" ] || break
    sleep 1
done
for _ in $(seq 600); do
    steps "$id" | grep -q "Sending web to the backup" && break
    sleep 0.3
done
echo "KILL REST"
ended "$id" | tee cut.out
grep -q "change $id: failed" cut.out
all_healthy
trine status
echo "START REST"
for _ in $(seq 120); do curl -s -o /dev/null http://10.0.2.2:8765/ && break; sleep 1; done
step "and comes back"
backup done

step "over sftp"
place "$sftp_to"

step "what the backups hold"
mark_rows=$(count ledger rows) mark_ticks=$(count web ticks)
for to in "$disk_to" "$rest_to" "$sftp_to"; do
    place "$to"
    steps "$(newest)" | grep -qx "Backed up all 2 apps."
    echo "all 2 apps are in $to"
done
sign_in
echo "FACTS ROWS=$mark_rows TICKS=$mark_ticks DB=$(secret ledger database) NOTE=$(secret web note | tr ' ' _)"
echo "FACTS BACKUP=$(owner '{"do":"show_backup_password"}' | json 'j["told"]["text"]')"
echo "test ended with 0"
R

cat >"$dir/new.sh" <<'R'
#!/bin/bash
. /share/guest.sh
. /share/facts.sh
new_box
reach
to=$(eval echo "\$$(cat from)_to")
images
step "a wrong password brings nothing back"
code=0
KEYS=$keys BACKUP=not-the-password python3 terminal.py "$password" trine restore-box "$to" --owner >wrong.out 2>&1 || code=$?
cat wrong.out
test "$code" != 0
grep -q "password doesn't open" wrong.out
test -z "$(health)"
step "restore-box from $to"
began=$SECONDS
KEYS=$keys BACKUP=$BACKUP python3 terminal.py "$password" trine restore-box "$to" --owner
echo "restored in $((SECONDS - began)) s"
all_healthy
trine status
counted ledger rows >/dev/null
counted web ticks >/dev/null
rows=$(count ledger rows) ticks=$(count web ticks)
echo "rows $ROWS -> $rows, ticks $TICKS -> $ticks"
test "$rows" -ge "$ROWS"
test "$ticks" -ge "$TICKS"
test "$(secret ledger database)" = "$DB"
test "$(secret web note | tr ' ' _)" = "$NOTE"
curl -fsS -H "Host: web.localhost:7474" http://127.0.0.1:7474/note.txt | grep -qx "typed by the owner"
step "the next backup from the new box"
test "$(goes_to)" = "$to"
backup done
echo "test ended with 0"
R

cp "$dir/guest.sh" "$dir/share/guest.sh"
cp "$dir/first.sh" "$dir/share/run"
chmod +x "$dir/share/run"
echo "--- first box"
: >"$dir/logs/first.log"
tests/host.sh run "$dir/share" 2400 >"$dir/logs/first.log" 2>&1 &
run=$! away=0
while kill -0 "$run" 2>/dev/null; do
    if [ "$away" = 0 ] && grep -q '^KILL REST' "$dir/logs/first.log"; then
        kill "$rest"
        away=1
    fi
    if [ "$away" = 1 ] && grep -q '^START REST' "$dir/logs/first.log"; then
        start_rest
        away=2
    fi
    sleep 0.2
done
wait "$run"
sed -n 's/^FACTS //p' "$dir/logs/first.log" | tr -d '\r' | tr ' ' '\n' >"$dir/share/facts.sh"
cp "$dir/system.img" "$dir/first.img"
for place in $places; do
    echo "$place" >"$dir/share/from"
    rm "$HOST_DISK"
    boot "new-$place" "$dir/new.sh" 1200
done
echo "all of it worked"
