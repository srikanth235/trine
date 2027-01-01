file() { web -u "admin:$SECRET_admin" "$@" /remote.php/dav/files/admin/kept.bin; }
seed() {
    head -c 3000000 /dev/urandom >kept.bin
    has "$(file -T kept.bin -o /dev/null -w '%{http_code}')" 201
}
verify() {
    file -o got.bin
    cmp kept.bin got.bin
    has "$(web -u admin:wrong -o /dev/null -w '%{http_code}' /remote.php/dav/files/admin/)" 401
    has "$(web /status.php)" '"installed":true'
}
