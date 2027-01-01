login() { web -H 'Content-Type: application/json' -d "{\"username\":\"owner\",\"password\":\"$1\"}" /audiobookshelf/login; }
api() {
    web -H "Authorization: Bearer $(field "$(login "$SECRET_admin")" '["user"]["accessToken"]')" \
        -H 'Content-Type: application/json' "$@"
}
library() { field "$(api /audiobookshelf/api/libraries)" '["libraries"][0]["id"]'; }
books() { api "/audiobookshelf/api/libraries/$(library)/items"; }
seed() {
    python3 -I checks/song.py audiobooks "Kept Author/Kept Book/one.wav"
    api -X POST "/audiobookshelf/api/libraries/$(library)/scan" >scanned
    for _ in $(seq 60); do
        if [[ $(books) == *'"Kept Book"'* ]]; then break; fi
        sleep 2
    done
    has "$(api -d "{\"libraryId\":\"$(library)\",\"name\":\"kept\",\"books\":[\"$(field "$(books)" '["results"][0]["id"]')\"]}" \
        /audiobookshelf/api/collections)" '"name":"kept"'
}
verify() {
    has "$(api /audiobookshelf/api/collections)" '"name":"kept"'
    has "$(books)" '"Kept Book"'
    has "$(login wrong)" Unauthorized
    has "$(web /audiobookshelf/status)" '"isInit":true'
}
