token() {
    field "$(web -d "username=changeme@example.com" --data-urlencode "password=$1" /api/auth/token)" '["access_token"]'
}
api() { web -H "Authorization: Bearer $(token "$SECRET_admin")" -H 'Content-Type: application/json' "$@"; }
seed() {
    has "$(api -d '{"name":"kept soup"}' /api/recipes)" kept-soup
}
verify() {
    has "$(api /api/recipes/kept-soup)" '"name":"kept soup"'
    # The password Mealie would have used is refused.
    has "$(web -d 'username=changeme@example.com&password=MyPassword' /api/auth/token)" '"detail"'
}
