admin() { web -b "VW_ADMIN=$(token)" "$@"; }
token() {
    web -o /dev/null -c - --data-urlencode "token=$SECRET_admin" /admin | awk '/VW_ADMIN/ { print $7 }'
}
seed() {
    has "$(admin -H 'Content-Type: application/json' -d '{"email":"kept@example.com"}' /admin/invite)" kept@example.com
}
verify() {
    has "$(admin /admin/users)" kept@example.com
    has "$(web -o /dev/null -w '%{http_code}' /admin/users)" 401
    # Signing up without an invitation is refused.
    has "$(web -H 'Content-Type: application/json' -d '{"email":"stranger@example.com"}' /identity/accounts/register/send-verification-email)" "Registration not allowed"
}
