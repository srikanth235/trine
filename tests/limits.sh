#!/bin/bash
# Apps that behave badly, next to one that doesn't: one floods its log, one eats memory and
# processes, one fills its disk, one keeps ending. The others and the box go on, the owner is told,
# and an agent is woken for the last. Slow: about 15 minutes. Needs what tests/machine.sh says.
# Usage: tests/limits.sh
set -euo pipefail
cd "$(dirname "$0")/.."
dir=build/apps/limits
mkdir -p build/apps
rm -rf "$dir"
mkdir -p "$dir/share"
. tests/machine.sh
cat >"$dir/run" <<'R'
#!/bin/bash
. /share/box.sh
. /share/apps.sh
# An app that does $2 besides serving a page.
rude() {
    cat >"$1.toml" <<T
name = "$1"
title = "$1"
about = "Misbehaves."
memory = "${3:-96M}"
disk = "${4:-256M}"
[web]
port = 80
[services.web]
image = "$nginx"
command = ["sh", "-c", "($2) & exec nginx -g 'daemon off;'"]
data = ["/keep"]
ready = 80
T
    chmod 644 "$1.toml"
}
page() { curl -s -m 20 -o /dev/null -w '%{http_code} %{time_total}' -H "Host: $1.localhost:7474" "http://127.0.0.1:7474/${2:-}"; }
answers() { case $(page "$1" "${2:-}") in 200*) ;; *) echo "$1 doesn't answer: $(page "$1")"; return 1 ;; esac; }
problems() { trine status --json | json '"\n".join((p["app"] or "box") + ": " + p["text"] for p in j["problems"])'; }
told() {
    for _ in $(seq "${3:-90}"); do
        if problems | grep -q "^$1: .*$2"; then problems | grep "^$1: .*$2"; return; fi
        sleep 2
    done
    echo "nobody was told about $1:"; problems; trine status
    return 1
}
journal() { du -sm "/run/log/journal/$(cat /etc/machine-id).trine" | cut -f1; }
flood_lines() { journalctl "$@" -b -q -o cat _SYSTEMD_UNIT=trine-app@flood.service | wc -l; }
memory_of() { cat "/sys/fs/cgroup/system.slice/system-trine\\x2dapp.slice/trine-app@$1.service/memory.$2"; }
quick() {
    local began ended
    began=$(date +%s%N)
    "$@" >/dev/null
    ended=$(date +%s%N)
    echo "    $* took $(((ended - began) / 1000000)) ms"
}

new_box
install_app web.toml "$note"
all_healthy 150 1

step "only the Trine VM journal is volatile and bounded"
test "$(systemctl show --value -p LogNamespace trine-app@web.service)" = trine
test "$(systemctl show --value -p LogNamespace trine-engine.service)" = ""
systemd-analyze cat-config systemd/journald@trine.conf >journal.conf
for setting in Storage=volatile RuntimeMaxUse=64M RuntimeMaxFileSize=4M RuntimeKeepFree=128M; do
    grep -qx "$setting" journal.conf
done
test ! -d "/var/log/journal/$(cat /etc/machine-id).trine"

step "an app that floods its log"
rude flood 'while :; do echo the same thing over and over and over and over and over and over; done'
before=$(journal)
install_app flood.toml
all_healthy 150 2
sleep 60
lines=$(flood_lines --namespace=trine)
echo "journal $before -> $(journal) MiB; $lines lines"
test "$lines" -gt 0
test "$(flood_lines)" -eq 0
# journald vacuums archived files, never the active one. Allow a rotation.
test "$(journal)" -le 72
quick trine logs flood
quick trine status
trine logs flood --lines 3
trine logs web --lines 200 | grep -q ticks
trine logs flood --lines 500 | grep "left out" | tail -2
test "$lines" -lt 20000
answers web note.txt
answers flood
follow trine remove flood --why "Too loud" >/dev/null

step "an app that eats memory and processes"
rude greedy 'sleep 20; while :; do tail /dev/zero; sleep 1; done & f() { f | f & }; sleep 25; f'
install_app greedy.toml
for _ in $(seq 12); do
    sleep 5
    echo "greedy $(($(memory_of greedy current) / 1048576)) of $(($(memory_of greedy max) / 1048576)) MiB, $(cat '/sys/fs/cgroup/system.slice/system-trine\x2dapp.slice/trine-app@greedy.service/pids.current') tasks; web $(page web note.txt); $(health)"
    answers web note.txt
done
quick trine status
trine logs greedy --lines 12
follow trine stop greedy --why "Too greedy" >/dev/null
no systemctl is-active --quiet trine-app@greedy
no pgrep -u app-greedy
follow trine remove greedy --why "Too greedy" >/dev/null

step "an app that fills its disk"
rude full 'sleep 5; dd if=/dev/zero of=/keep/big bs=1M; echo it is full; sync'
install_app full.toml
told full "almost full"
answers web note.txt
answers full
sed -i 's/^disk = .*/disk = "1G"/; s/dd if/[ -e \/keep\/big ] || dd if/' full.toml
install_app full.toml
sleep 5
trine status | grep '^full '
no eval 'problems | grep "^full:"'
follow trine remove full --why "Done" >/dev/null

step "a VM that is killed again and again"
for _ in $(seq 7); do
    systemctl kill -s KILL trine-app@web 2>/dev/null || :
    sleep 4
done
told web . 30
trine status
all_healthy 150 1
answers web note.txt

step "an app that keeps ending, and an agent that is woken for it"
rude broken 'sleep 100000'
cp broken.toml /home/ana/broken.toml
rude broken '[ ! -e /keep/went ] || sleep 4 && [ ! -e /keep/went ] || nginx -s quit; sleep 90; touch /keep/went; sync; nginx -s quit'
# Stands in for the owner's agent. Trine's prompt is the last argument.
cat >/home/ana/woken.sh <<'W'
#!/bin/sh
exec 2>&1
echo "I am $(id -un)"
printf '%s\n' "$1" | head -c 400; echo
trine logs broken --lines 3
trine apply /home/ana/broken.toml --why "It ended by itself"
W
chmod 755 /home/ana/woken.sh
chown ana: /home/ana/broken.toml
printf '[wake]\nuser = "ana"\ncommand = ["/home/ana/woken.sh"]\n' >>/etc/trine/config.toml
systemctl restart trine-engine
sleep 3
sign_in
install_app broken.toml
told broken . 120
trine status
woken() { journalctl -b -q -o cat -u trine-wake; }
for _ in $(seq 150); do
    if woken | grep -q "I am ana"; then break; fi
    sleep 4
done
for _ in $(seq 60); do systemctl is-active --quiet trine-wake || break; sleep 2; done
woken
woken | grep -q "I am ana"
# The unattended agent proposed a command change. The fixture owner reviews it separately.
review_fixture "$(newest)" apply /home/ana/broken.toml
all_healthy 90 2
no eval 'problems | grep "^broken:"'
trine status
trine changes --limit 3
answers web note.txt

step "many visitors at once"
# Trine lets one app have 100 connections at a time.
seq 400 | xargs -P 90 -I{} curl -s -m 60 -o /dev/null -w '%{http_code}\n' -H "Host: web.localhost:7474" http://127.0.0.1:7474/note.txt | sort | uniq -c | tee visitors.out
grep -qx ' *400 200' visitors.out
all_healthy 60 2
echo "all of it worked"
R
boot limits "$dir/run" "${LIMITS_TIME:-2400}"
grep -q "all of it worked" "$dir/logs/limits.log"
