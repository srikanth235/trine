api() { web -u "owner:$SECRET_admin" -H 'Content-Type: application/json' "$@"; }
seed() {
    has "$(api -d '{"name":"kept","auto_init":true}' /api/v1/user/repos)" '"full_name":"owner/kept"'
}
verify() {
    has "$(api /api/v1/repos/owner/kept/contents/README.md)" '"name":"README.md"'
    has "$(web /user/sign_up)" "Registration is disabled"
}
