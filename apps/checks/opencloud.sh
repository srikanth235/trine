file() { web -u "admin:$SECRET_system" "$@" /remote.php/webdav/kept.bin; }
seed() {
    head -c 3000000 /dev/urandom >kept.bin
    has "$(file -T kept.bin -o /dev/null -w '%{http_code}')" 200
}
# When this fails, it may work over http:// again: try it in a browser, then correct `needs_https` and `first_use`.
refuses_http() {
    has "$(web -H 'X-Forwarded-Proto: http' -o /dev/null -w '%{http_code}' /)" 308
}
verify() {
    refuses_http
    file -o got.bin
    cmp kept.bin got.bin
    has "$(web -u admin:wrong -o /dev/null -w '%{http_code}' /remote.php/webdav/)" 401
}
