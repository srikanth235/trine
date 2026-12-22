api() { web -u "opencode:$SECRET_server" -H 'Content-Type: application/json' "$@"; }
seed() {
    has "$(api -d '{"title":"kept","location":{"directory":"/root"}}' /api/session)" '"id"'
}
verify() {
    has "$(api /api/session)" kept
    has "$(web -o /dev/null -w '%{http_code}' /api/session)" 401
}
