me='MediaBrowser Client="Check", Device="Check", DeviceId="check", Version="1"'
login() {
    web -H "Authorization: $me" -H 'Content-Type: application/json' -d "{\"Username\":\"owner\",\"Pw\":\"$1\"}" \
        "${@:2}" /Users/AuthenticateByName
}
api() {
    web -H "Authorization: $me, Token=\"$(field "$(login "$SECRET_admin")" '["AccessToken"]')\"" \
        -H 'Content-Type: application/json' "$@"
}
songs() { api '/Items?Recursive=true&IncludeItemTypes=Audio'; }
seed() {
    has "$(api -d '{"Name":"kept"}' /Users/New)" '"Name":"kept"'
    python3 -I checks/song.py music "Kept Artist/Kept Album/kept song.wav"
    api -X POST /Library/Refresh
    for _ in $(seq 60); do
        if [[ $(songs) == *'"kept song"'* ]]; then return; fi
        sleep 2
    done
    songs
    return 1
}
verify() {
    has "$(api /Users)" '"Name":"kept"'
    has "$(songs)" '"kept song"'
    has "$(login wrong -o /dev/null -w '%{http_code}')" 401
    # Nobody else can make the first account.
    has "$(web -o /dev/null -w '%{http_code}' /Startup/User)" 401
}
