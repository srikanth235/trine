#!/bin/bash
# Every app of the catalog on a real server with real internet: Trine downloads it, someone signs in and
# stores something, and after a restart it is still there. Also what only works with internet:
# a feed that is read, and the models that Immich searches with.
# Usage: HERE=1 tests/catalog.sh [APP...]    tests/host/here says what HERE does.
set -euo pipefail
cd "$(dirname "$0")/.."
dir=build/apps/catalog
rm -rf "$dir"
mkdir -p "$dir/share"
. tests/machine.sh
cp -r apps/checks "$dir/share/"
if [ $# = 0 ]; then set -- $(basename -s .toml apps/*.toml); fi
echo "$*" >"$dir/share/apps"
# A program of its own for each app, so that it ends at its first mistake.
cat >"$dir/share/one" <<'R'
#!/bin/bash
. /share/box.sh
app=$1
owner() { sign_in; ask "{\"op\":\"propose\",\"action\":$1,\"reason\":\"For the test\"}"; }
# The app, and Pocket ID where the app brought it along.
everything_healthy() { all_healthy 300 "$(health | wc -w)"; }
# Runs a part of apps/checks/APP.sh with the secrets that Trine made.
part() {
    local name given=(APP="$app" URL="http://$app.localhost:7474")
    for name in $(trine app "$app" --json | json '" ".join(j["secrets"])'); do
        given+=("SECRET_$name=$(owner "{\"do\":\"show_secret\",\"app\":\"$app\",\"secret\":\"$name\"}" | json 'j["told"]["text"]')")
    done
    env "${given[@]}" bash -c "set -euo pipefail; . checks/common.sh; . checks/$app.sh; $1"
}
trine catalog "$app" >"$app.toml"
# Nobody signs in at Pocket ID here. This turns on the app's own sign-in, as its file says to when Pocket ID is down.
if [ -f "checks/$app.sed" ]; then sed -i -f "checks/$app.sed" "$app.toml"; fi
chmod 644 "$app.toml"
began=$SECONDS
install_app "$app.toml"
echo "installed after $((SECONDS - began)) s"
everything_healthy
part "seed; verify"
echo "in use after $((SECONDS - began)) s"
# What needs the internet: a feed that is read, and the model that Immich searches with.
case $app in
miniflux)
    part '
        has "$(api -H "Content-Type: application/json" -d "{\"feed_url\":\"https://github.com/miniflux/v2/releases.atom\",\"category_id\":1}" /v1/feeds)" feed_id
        test "$(field "$(api /v1/entries)" "[\"total\"]")" -gt 0'
    echo "it read a feed"
    ;;
immich)
    part '
        for _ in $(seq 60); do
            found=$(api -H "Content-Type: application/json" -d "{\"query\":\"a colourful pattern\"}" /api/search/smart || :)
            if grep -q kept.png <<<"$found"; then exit; fi
            sleep 10
        done
        echo "${found:0:600}"
        exit 1'
    echo "it finds the photo by what is on it"
    ;;
esac
began=$SECONDS
follow trine restart "$app" --why "For the test" >restart.out || { cat restart.out; exit 1; }
everything_healthy
part verify
echo "restarted, with its data, after $((SECONDS - began)) s"
R
cat >"$dir/run" <<'R'
#!/bin/bash
. /share/box.sh
new_box
failed=()
for app in $(cat apps); do
    step "$app"
    bash one "$app" || {
        failed+=("$app")
        echo "FAILED: $app"
        trine logs "$app" --lines 40 || :
    }
    trine status || :
    # Room for the next. An app that never got to run has nothing to take away.
    if test -e "/var/lib/trine/apps/$app"; then
        sign_in
        for what in remove erase; do
            id=$(ask "{\"op\":\"propose\",\"action\":{\"do\":\"$what\",\"app\":\"$app\"},\"reason\":\"Room for the next\"}" | json 'j["id"]') &&
                follow trine wait "$id" >/dev/null || failed+=("$what $app")
        done
        no test -e "/var/lib/trine/apps/$app" || failed+=("data of $app")
    fi
    df -h /var/lib/trine | tail -1
done
echo "FAILED APPS: ${failed[*]:-none}"
test "${#failed[@]}" = 0
echo "all of it worked"
R
boot catalog "$dir/run" "${CATALOG_TIME:-7200}"
