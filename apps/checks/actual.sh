login() { web -H 'Content-Type: application/json' -d "{\"password\":\"$1\"}" /account/login; }
token() { field "$(login "$SECRET_admin")" '["data"]["token"]'; }
# What the browser does when it uploads a budget, with made-up bytes.
seed() {
    head -c 100000 /dev/urandom >kept.bin
    has "$(web -H "X-ACTUAL-TOKEN: $(token)" -H 'X-ACTUAL-FILE-ID: kept' -H 'X-ACTUAL-NAME: kept' \
        -H 'X-ACTUAL-FORMAT: 2' -H 'Content-Type: application/encrypted-file' --data-binary @kept.bin /sync/upload-user-file)" '"status":"ok"'
}
verify() {
    has "$(web -H "X-ACTUAL-TOKEN: $(token)" /sync/list-user-files)" '"name":"kept"'
    web -H "X-ACTUAL-TOKEN: $(token)" -H 'X-ACTUAL-FILE-ID: kept' -o got.bin /sync/download-user-file
    cmp kept.bin got.bin
    has "$(login wrong)" invalid-password
    has "$(web /account/needs-bootstrap)" '"bootstrapped":true'
}
