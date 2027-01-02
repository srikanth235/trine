# Talks to the app's web page the way the box's web server does.
web() { # web [curl options...] /path
    local args=("${@:1:$#-1}") path=${!#}
    curl -sS --max-time 120 --unix-socket "/run/trine/web/$APP.sock" \
        -H "Host: ${URL#http://}" "${args[@]}" "$URL$path"
}
# Fails, and shows what came instead, when the answer doesn't hold the text.
has() { # has ANSWER TEXT
    if ! grep -qF -- "$2" <<<"$1"; then
        echo "wanted \"$2\", got: ${1:0:600}"
        return 1
    fi
}
# One value out of a JSON answer: field ANSWER '["token"]'
field() {
    python3 -c 'import json,sys; print(eval("json.loads(sys.argv[1])"+sys.argv[2]))' "$1" "$2"
}
