admin() { web -b "VW_ADMIN=$(token)" "$@"; }
token() {
    web -o /dev/null -c - --data-urlencode "token=$SECRET_admin" /admin | awk '/VW_ADMIN/ { print $7 }'
}
seed() {
    has "$(admin -H 'Content-Type: application/json' -d '{"email":"kept@example.com"}' /admin/invite)" kept@example.com
}
# The admin page works over http://, and the page people use does not. When this fails, the web vault
# may accept http:// again: try it in a browser, then correct `needs_https` and `first_use`.
refuses_http() {
    local page main
    page=$(web /)
    main=$(grep -oE 'app/main\.[0-9a-f]+\.js' <<<"$page")
    has "$(web "/${main%%$'\n'*}")" "All URLs must use HTTPS"
}
verify() {
    refuses_http
    has "$(admin /admin/users)" kept@example.com
    has "$(web -o /dev/null -w '%{http_code}' /admin/users)" 401
    # Signing up without an invitation is refused.
    has "$(web -H 'Content-Type: application/json' -d '{"email":"stranger@example.com"}' /identity/accounts/register/send-verification-email)" "Registration not allowed"
}
