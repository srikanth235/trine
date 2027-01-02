api() { web -u "admin:$SECRET_admin" -H 'Content-Type: application/json' "$@"; }
seed() {
    has "$(api -X POST -d '{"title":"kept"}' /v1/categories)" kept
}
verify() {
    has "$(api /v1/categories)" kept
    has "$(web -u admin:wrong /v1/me)" "access unauthorized"
}
