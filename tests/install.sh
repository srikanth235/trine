#!/bin/bash
# The owner's first day, on an emulated Ubuntu 24.04 box with systemd and KVM: install, set up,
# connect an agent, install apps, back up and restore, wake an agent, upgrade, remove. Slow: several
# minutes. The emulated KVM sometimes stops a VM with KVM_EXIT_INTERNAL_ERROR; run it again then.
# Needs `tests/host.sh build`, packages from `packaging/build.sh`, and internet once for the images.
# Usage: tests/install.sh [IMAGE]    IMAGE is another system, as tests/cloud.sh takes it. With PI=4 or
#                                    PI=5 it is a Raspberry Pi's, as tests/pi.sh takes it
#
# `INSTALL_FIRST=FILE` is a script that runs first, such as one that sets a proxy. `PACKAGES` is where
# the packages are, such as some that were built on an older system. `UPGRADE_FROM` is where those of an
# older release are, with its install.sh, to start with those.
set -euo pipefail
cd "$(dirname "$0")/.."
image=mirror.gcr.io/library/nginx:1.28-alpine
dir=build/apps/install
[ $# = 0 ] || dir=$dir-$(basename "$1" .qcow2)
arch=amd64 machine=x86_64 example=(cargo run -q --release -p trine-host --example)
if [ -n "${PI:-}" ]; then
    dir=build/apps/install-pi arch=arm64 machine=aarch64
    # So that it downloads what is for ARM. Needs qemu-user-static.
    export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc
    export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUNNER="qemu-aarch64-static -L /usr/aarch64-linux-gnu"
    example=("${example[@]:0:4}" --target aarch64-unknown-linux-gnu "${example[@]:4}")
    # There is no network, so what the package needs comes along.
    if [ ! -d "$dir/needed" ]; then
        mkdir -p "$dir/needed.part"
        debian=http://deb.debian.org/debian
        curl -fsSL "$debian/dists/trixie/main/binary-arm64/Packages.xz" | xz -dc >"$dir/index"
        for name in squashfs-tools liblzo2-2 libnss-myhostname; do
            file=$(awk -v name="$name" '$1 == "Package:" { this = $2 == name } this && $1 == "Filename:" { print $2 }' "$dir/index")
            curl -fsSL -o "$dir/needed.part/$name.deb" "$debian/$file"
        done
        rm "$dir/index"
        mv "$dir/needed.part" "$dir/needed"
    fi
fi
if [ ! -f "$dir/pulled/refs.json" ]; then
    "${example[@]}" apps pull "$dir/pulled" "$image"
fi
# One of the apps in the catalog, as the package has it, and Pocket ID, which comes along with it. The
# test owner reviews the digest.
"${example[@]}" check pull "build/check/store${PI:+-pi}" "$dir/shipped" apps/vaultwarden.toml apps/pocket-id.toml
# What a paired device and the box find each other by.
relay=(--release -p trine-door --example relay) built=release
if [ -n "${PI:-}" ]; then
    relay+=(--target aarch64-unknown-linux-gnu) built=aarch64-unknown-linux-gnu/release
fi
cargo build -q "${relay[@]}"
cp "${CARGO_TARGET_DIR:-target}/$built/examples/relay" "$dir/"
packages=${PACKAGES:-build/packages}
cp install.sh tests/machine/decision.py "$packages/trine-$arch.deb" "$packages/trine-$machine.rpm" "$dir/"
cp "${INSTALL_FIRST:-/dev/null}" "$dir/first"
older=${UPGRADE_FROM:-$packages}
cp "$older/trine-$arch.deb" "$dir/older.deb"
cp "$older/trine-$machine.rpm" "$dir/older.rpm"
cp "${UPGRADE_FROM:-.}/install.sh" "$dir/older.sh"
# By its digest, the image is found on the box without asking the registry.
digest=$(sed 's/.*"\(sha256:[0-9a-f]*\)".*/\1/' "$dir/pulled/refs.json")
cat >"$dir/web.toml" <<T
name = "web"
title = "Web"
about = "A test page."
memory = "128M"
disk = "64M"
[web]
port = 80
[services.web]
image = "$image@$digest"
# Writes a line to its disk at each start, so that a restore can be seen.
command = ["sh", "-c", "echo start >>/keep/starts; ln -sf /keep/starts /usr/share/nginx/html/starts.txt; exec nginx -g 'daemon off;'"]
data = ["/keep"]
ready = 80
T
# The disk with this folder is as big as what is in it. This makes way for the backups, of which Trine
# keeps 512 MiB free. It takes no room here.
truncate -s 1G "$dir/room"
cat >"$dir/terminal.py" <<'P'
# Runs an owner's command on a terminal of its own and types the password when asked, or chooses it.
import os, pty, sys
pid, terminal = pty.fork()
if pid == 0:
    os.execvp(sys.argv[2], sys.argv[2:])
seen = b""
while True:
    try:
        some = os.read(terminal, 1024)
    except OSError:
        break
    seen += some
    sys.stdout.write(some.decode(errors="replace"))
    if seen.endswith((b"password: ", b"dashboard: ", b"again: ")):
        os.write(terminal, (sys.argv[1] + "\n").encode())
        seen = b""
sys.exit(os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]))
P
cat >"$dir/run" <<'R'
#!/bin/bash
set -euo pipefail
trap 'echo "FAILED at line $LINENO"; trine change "$(newest)" || :; journalctl --no-pager --quiet --lines=60 -u "trine-*"' ERR
export DEBIAN_FRONTEND=noninteractive
password="a password of the owner"
step() { echo; echo "== $*"; }
# `set -e` overlooks a `!`, so this says what should no longer be so.
no() { if "$@"; then echo "still true: $*"; return 1; fi; }
running() { grep -qx 'trine.*' /proc/[0-9]*/comm 2>/dev/null; }
ask() { curl -fsS -H "Authorization: Bearer ${token:-}" -d "$1" http://localhost:7474/api; }
field() { python3 -c 'import json,sys; print(json.load(sys.stdin)[sys.argv[1]])' "$1"; }
page() { curl -fsS --max-time 20 -H "Host: web.localhost:7474" http://127.0.0.1:7474/; }
process() { systemctl show -p MainPID --value trine-app@web; }
starts() { curl -fsS --max-time 20 -H "Host: web.localhost:7474" http://127.0.0.1:7474/starts.txt | wc -l; }
healthy() {
    for _ in $(seq 60); do
        if page >/dev/null 2>&1; then return; fi
        sleep 2
    done
    return 1
}
newest() { trine changes --limit 1 --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["changes"][0]["id"])'; }
# What a change does by itself, like the parts of a plan, is newer than the change.
follow() {
    local code=0 id proof
    "$@" || code=$?
    id=$(newest)
    if [ "$code" = 3 ]; then
        proof=$(trine change "$id" --json | python3 /share/decision.py '{}' "${@:2}") || return 1
        ask "$proof" >/dev/null || return 1
        code=5
    fi
    while [ "$code" = 5 ]; do
        code=0
        trine wait "$id" || code=$?
    done
    return "$code"
}

if command -v apt-get >/dev/null; then
    package=./trine-$(dpkg --print-architecture).deb older=./older.deb
    again() { apt-get install -y --reinstall -o Dpkg::Options::=--force-confold "$package"; }
    remove() { apt-get remove -y trine; }
    purge() { apt-get purge -y trine; }
else
    package=./trine-$(uname -m).rpm older=./older.rpm
    again() { dnf reinstall -y "$package"; }
    remove() { dnf remove -y trine; }
    purge() { rm -rf /var/lib/trine /var/lib/trine-door /etc/trine; }
fi
if [ -d needed ]; then dpkg -i needed/*.deb >/dev/null; fi
# What a package only recommends can't be fetched without a network.
if [ -d /etc/apt ]; then echo 'APT::Install-Recommends "false";' >/etc/apt/apt.conf.d/99-test; fi
sh ./first

step install
python3 terminal.py "$password" sh older.sh "$older" | tee install.out
# It ends with what the owner's phone scans, or has typed.
if cmp -s older.sh install.sh; then grep -q "and type this" install.out; fi
step doctor
trine doctor
step "what systemd thinks of the units"
for unit in engine web proxy door; do
    test "$(systemctl is-active trine-$unit)" = active
    systemd-analyze security --no-pager trine-$unit | tail -1
done

step "set up again with a code, and sign in"
trine setup-code >code.out
code=$(sed -n 's|.*/set-up#\([0-9a-f-]*\).*|\1|p' code.out)
curl -fsS http://localhost:7474/set-up | grep -q "<div"
token=$(ask "{\"op\":\"set_up\",\"code\":\"$code\",\"password\":\"$password\"}" | field token)
token=
token=$(ask "{\"op\":\"sign_in\",\"password\":\"$password\"}" | field token)
ask '{"op":"status"}' | field reply

step "connect the agents of a user"
useradd -m ana
mkdir -p /home/ana/.local/bin
# Stands in for Claude Code.
printf '#!/bin/sh\n' >/home/ana/.local/bin/claude
chmod 755 /home/ana/.local/bin/claude
cp web.toml terminal.py /home/ana/
chown -R ana: /home/ana
# From here on `trine` is what ana's agents run, without a token.
as_ana() { runuser -u ana -- env HOME=/home/ana "$@"; }
trine() { as_ana trine "$@"; }
no trine status
as_ana python3 /home/ana/terminal.py "$password" trine connect-agents claude
as_ana test -s /home/ana/.claude/skills/trine/SKILL.md
trine status
# Root isn't let in with ana, and neither is who asks over the network.
no command trine status
no curl -fsS -d '{"op":"status","agent":"claude"}' http://localhost:7474/api
# Claude Code says so in the environment of what it runs.
as_ana CLAUDECODE=1 trine status | grep "claude@ana"

# It is built for this computer's C library, and the box may have an older one.
if ! ldd relay 2>&1 | grep "not found"; then
    step "a cloud session reaches the box through the door, with its key"
    printf 'relay = "http://127.0.0.1:7477"\n' >>/etc/trine/config.toml
    ./relay 127.0.0.1:7477 &
    systemctl restart trine-engine trine-door
    for _ in $(seq 10); do
        sleep 2
        if python3 terminal.py "$password" trine pair phone --cloud --owner >pair.out; then break; fi
    done
    key=$(sed -n 's/.*TRINE_KEY=\([^[:space:]]*\).*/\1/p' pair.out)
    from_afar() { as_ana TRINE_KEY="$key" trine status; }
    from_afar | grep "shell@phone"
    # It stays the same box, and nobody else can pass for it.
    systemctl restart trine-door
    from_afar | grep "shell@phone"
    test "$(stat -c %U:%a /var/lib/trine-door/key)" = trine-door:600
fi

step "install an app"
cp pulled/state/images/* /var/lib/trine/image-store/images/
cd /home/ana
follow trine apply web.toml --why "To try the box"
healthy
pid=$(process)
echo "app process $pid"

step "install an app from the catalog"
trine catalog
# There is no internet here. The catalog file already names the image by digest.
for app in pocket-id vaultwarden; do
    trine catalog $app >$app.toml
    grep -q '@sha256:' $app.toml
done
# It asks who comes, so it brings Pocket ID along. Trine clears out an image that no app uses, so here
# the parts of that plan come one by one, each with its image.
code=0
trine apply vaultwarden.toml --why "To keep passwords" || code=$?
test "$code" = 3
plan=$(newest)
trine change "$plan" --json >plan.json
grep -q '"do": *"plan"' plan.json
python3 /share/decision.py '{}' apply vaultwarden.toml <plan.json >/dev/null
ask "{\"op\":\"reject\",\"id\":$plan}" >/dev/null
for app in pocket-id vaultwarden; do
    cp /share/shipped/state/images/* /var/lib/trine/image-store/images/
    follow trine apply $app.toml --why "To keep passwords"
    trine app $app --json | grep -q '"health": *"healthy"'
done
curl -fsS --max-time 20 -H "Host: vaultwarden.localhost:7474" http://127.0.0.1:7474/ | grep "Vaultwarden Web</title>"
for app in vaultwarden pocket-id; do follow trine remove $app --why "The box is small"; done

step "apps go on running when the engine and the web server restart"
systemctl restart trine-engine trine-web
sleep 3
healthy
test "$(process)" = "$pid"

step "a change copies the disk, under the engine's sandbox"
sed 's/memory = "128M"/memory = "160M"/' web.toml >bigger.toml
follow trine apply bigger.toml --why "More room"
follow trine undo "$(trine changes web --json | python3 -c 'import json,sys; print([c for c in json.load(sys.stdin)["changes"] if c["can_undo"]][0]["id"])')" --why "As before"
healthy
pid=$(process)

step "a change whose service keeps ending is put back early"
sed 's/^command = .*/command = ["sh", "-c", "echo broken; exit 1"]/' web.toml >broken.toml
began=$SECONDS code=0
follow trine apply broken.toml --why "An update that doesn't work" || code=$?
echo "put back after $((SECONDS - began)) s"
test "$code" = 4
# Without that, it would take the 3 minutes that an app has to get healthy.
test "$((SECONDS - began))" -lt 150
healthy
pid=$(process)

step "a backup to another disk, under the engine's sandbox"
# /share is a disk of its own.
rm -f /share/room
before=$(starts)
follow trine backup-to /share/backup --why "Before the upgrade"
# The first one begins by itself.
backed_up() { trine status --json | python3 -c 'import json,sys; sys.exit(json.load(sys.stdin)["backup"]["last_good"] is None)'; }
for _ in $(seq 120); do backed_up && break; sleep 2; done
backed_up
test -f /share/backup/config
trine status | grep -i backup
healthy

step "restore from the backup"
follow trine restart web --why "To write something the backup doesn't have"
healthy
test "$(starts)" = "$((before + 2))"
copy=$(trine app web --json | python3 -c 'import json,sys; print([c["id"] for c in json.load(sys.stdin)["copies"] if c["kept"] == "backup"][0])')
follow trine restore web "$copy" --why "As it was at the backup"
healthy
# What the backup had, and the line from this start.
test "$(starts)" = "$((before + 1))"
pid=$(process)

step "the engine can start the owner's agent, under its sandbox"
printf '[wake]\nuser = "ana"\ncommand = ["/bin/true"]\n' >>/etc/trine/config.toml
systemctl restart trine-engine
sleep 3
python3 terminal.py "$password" trine test-wake | tee wake.out
for _ in $(seq 30); do systemctl is-active --quiet trine-wake || break; sleep 1; done
journalctl --no-pager --quiet -u trine-wake | tail -5
journalctl --no-pager --quiet -u trine-wake | grep -q Started
# It could read its token and tell the engine how it went.
finished() { trine status | grep "The agent finished."; }
for _ in $(seq 20); do finished && break; sleep 2; done
finished
healthy
pid=$(process)

step "install the package again, while the app runs"
cd "$OLDPWD"
upgrade=again
if ! cmp -s "$older" "$package"; then upgrade="sh install.sh $package"; fi
$upgrade >package.out 2>&1 || { cat package.out; false; }
sleep 3
healthy
test "$(process)" = "$pid"
trine status
token=
token=$(ask "{\"op\":\"sign_in\",\"password\":\"$password\"}" | field token)

step "doctor finds nothing broken"
command trine doctor --json >doctor.json || { cat doctor.json; false; }
command trine doctor

step "remove keeps the data, purge deletes it"
remove >package.out 2>&1 || { cat package.out; false; }
no systemctl is-active --quiet trine-app@web
no systemctl is-active --quiet trine-engine
no running
test -f /var/lib/trine/trine.db
test -f /var/lib/trine/apps/web/disk
purge >package.out 2>&1 || { cat package.out; false; }
no test -e /var/lib/trine
no test -e /var/lib/trine-door
no test -e /etc/trine/config.toml
echo "all of it worked"
R
chmod +x "$dir/run"
export HOST_MEMORY=4096
if [ $# = 0 ]; then
    tests/host.sh run "$dir" "${INSTALL_TIME:-900}"
elif [ -n "${PI:-}" ]; then
    tests/pi.sh "$1" "$dir" "${INSTALL_TIME:-3600}"
else
    tests/cloud.sh "$1" "$dir" "${INSTALL_TIME:-2400}"
fi
