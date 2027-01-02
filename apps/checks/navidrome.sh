# What phone apps speak. It gets past the sign-in service with a name and a password.
ask() { web -G -d 'v=1.16.1&c=check&f=json' --data-urlencode "p=$1" "${@:3}" "/rest/$2"; }
api() { ask "$SECRET_cookie" "$@" -d u=admin; }
seed() {
    python3 -I checks/song.py music "kept song.wav"
    for _ in $(seq 60); do
        # It refuses while it still looks through the folder from before the song was there.
        api startScan >/dev/null
        if [[ $(api search3 -d query=kept) == *'"title":"kept song"'* ]]; then break; fi
        sleep 2
    done
    has "$(api createPlaylist -d name=kept -d "songId=$(field "$(api search3 -d query=kept)" \
        '["subsonic-response"]["searchResult3"]["song"][0]["id"]')")" '"status":"ok"'
}
verify() {
    has "$(api getPlaylists)" '"name":"kept","songCount":1'
    has "$(ask wrong ping -d u=admin)" "Wrong username or password"
    # A browser can't say who it is. Only the sign-in service can.
    has "$(web -H 'X-Forwarded-Preferred-Username: admin' '/rest/ping?v=1.16.1&c=check&f=json')" '"status":"failed"'
    has "$(web -H 'X-Forwarded-Preferred-Username: admin' -o /dev/null -w '%{http_code}' /api/user)" 401
}
