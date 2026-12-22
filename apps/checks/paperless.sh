api() { web -u "admin:$SECRET_admin" "$@"; }
# A one-page PDF with a word in it, to be recognised and indexed.
pdf() {
    python3 -I - <<'P'
stream = b"BT /F1 24 Tf 72 700 Td (Zanzibar keeps this invoice) Tj ET"
objects = [
    b"<</Type/Catalog/Pages 2 0 R>>",
    b"<</Type/Pages/Kids[3 0 R]/Count 1>>",
    b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Resources<</Font<</F1 4 0 R>>>>/Contents 5 0 R>>",
    b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>",
    b"<</Length %d>>stream\n%s\nendstream" % (len(stream), stream),
]
out, at = b"%PDF-1.4\n", []
for n, body in enumerate(objects, 1):
    at.append(len(out))
    out += b"%d 0 obj%s endobj\n" % (n, body)
table = len(out)
out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objects) + 1)
out += b"".join(b"%010d 00000 n \n" % a for a in at)
out += b"trailer<</Size %d/Root 1 0 R>>\nstartxref\n%d\n%%%%EOF\n" % (len(objects) + 1, table)
open("kept.pdf", "wb").write(out)
P
}
seed() {
    pdf
    api -F document=@kept.pdf /api/documents/post_document/
    echo
    for _ in $(seq 120); do
        if api '/api/documents/?query=zanzibar' | grep -q '"count":1'; then return; fi
        sleep 5
    done
    api /api/tasks/
    return 1
}
verify() {
    has "$(api '/api/documents/?query=zanzibar')" '"count":1'
    has "$(api -o - "/api/documents/$(field "$(api /api/documents/)" '["results"][0]["id"]')/download/" | head -c 8)" %PDF
    has "$(web -u admin:wrong -o /dev/null -w '%{http_code}' /api/documents/)" 401
}
