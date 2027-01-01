page=$URL/
login() {
    local flow
    flow=$(field "$(web -d "{\"client_id\":\"$page\",\"redirect_uri\":\"$page\",\"handler\":[\"homeassistant\",null]}" /auth/login_flow)" '["flow_id"]')
    web -d "{\"client_id\":\"$page\",\"username\":\"owner\",\"password\":\"$1\"}" "/auth/login_flow/$flow"
}
token() {
    field "$(web -d grant_type=authorization_code --data-urlencode "client_id=$page" \
        -d "code=$(field "$(login "$SECRET_admin")" '["result"]')" /auth/token)" '["access_token"]'
}
api() { web -H "Authorization: Bearer $(token)" -H 'Content-Type: application/json' "$@"; }
# At noon the kept automation does nothing.
seed() {
    has "$(api -d '{"alias":"kept","triggers":[{"trigger":"time","at":"12:00:00"}],"conditions":[],"actions":[]}' \
        /api/config/automation/config/kept)" '"ok"'
}
verify() {
    has "$(api /api/config/automation/config/kept)" '"alias":"kept"'
    for _ in $(seq 30); do
        if [[ $(api /api/states) == *'"automation.kept"'* ]]; then break; fi
        sleep 2
    done
    has "$(api /api/states/automation.kept)" '"state":"on"'
    has "$(login wrong)" invalid_auth
    # Nobody else can make the first account. After a start it doesn't even answer.
    has "403 404" "$(web -o /dev/null -w '%{http_code}' \
        -d "{\"client_id\":\"$page\",\"name\":\"x\",\"username\":\"x\",\"password\":\"x\",\"language\":\"en\"}" /api/onboarding/users)"
}
