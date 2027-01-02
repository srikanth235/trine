api() { web -H "X-API-Key: $SECRET_api" -H 'Content-Type: application/json' "$@"; }
seed() {
    has "$(api -d '{"username":"kept","email":"kept@people.invalid","firstName":"Kept","displayName":"Kept"}' /api/users)" '"username":"kept"'
}
verify() {
    has "$(api '/api/users?search=kept')" '"username":"kept"'
    has "$(web -H 'X-API-Key: wrong' -o /dev/null -w '%{http_code}' /api/users)" 401
    has "$(web /.well-known/openid-configuration)" "\"issuer\":\"$URL\""
}
