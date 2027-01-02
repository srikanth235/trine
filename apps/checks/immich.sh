login() {
    web -H 'Content-Type: application/json' -d "{\"email\":\"admin@immich.localhost\",\"password\":\"$1\"}" /api/auth/login
}
api() { web -H "Authorization: Bearer $(field "$(login "$SECRET_admin")" '["accessToken"]')" "$@"; }
photo() {
    python3 -I - <<'P'
import struct, zlib
def part(kind, data):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
rows = b"".join(b"\0" + bytes((x * 4, y * 4, 128)[i % 3] for x in range(64) for i in range(3)) for y in range(64))
png = b"\x89PNG\r\n\x1a\n" + part(b"IHDR", struct.pack(">IIBBBBB", 64, 64, 8, 2, 0, 0, 0))
open("kept.png", "wb").write(png + part(b"IDAT", zlib.compress(rows)) + part(b"IEND", b""))
P
}
id() { field "$(api -H 'Content-Type: application/json' -d '{"originalFileName":"kept.png"}' /api/search/metadata)" '["assets"]["items"][0]["id"]'; }
seed() {
    photo
    has "$(api -F assetData=@kept.png -F filename=kept.png -F deviceAssetId=kept -F deviceId=check \
        -F fileCreatedAt=2026-01-02T03:04:05.000Z -F fileModifiedAt=2026-01-02T03:04:05.000Z /api/assets)" '"status":"created"'
    for _ in $(seq 120); do
        if [ "$(api -o /dev/null -w '%{http_code}' "/api/assets/$(id)/thumbnail")" = 200 ]; then return; fi
        sleep 5
    done
    echo "no thumbnail"
    return 1
}
verify() {
    api -o got.png "/api/assets/$(id)/original"
    cmp kept.png got.png
    has "$(login wrong-password)" 'Incorrect email or password'
    has "$(web /api/server/config)" '"isInitialized":true'
}
