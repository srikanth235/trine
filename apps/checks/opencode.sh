# It has no password of its own. Trine's web server asks who comes, and this check goes past it.
api() { web -H 'Content-Type: application/json' "$@"; }
seed() {
    has "$(api -d '{"title":"kept","location":{"directory":"/root"}}' /api/session)" '"id"'
}
verify() {
    has "$(api /api/session)" kept
}
