#!/bin/bash
set -euo pipefail
umask 077
cd "$(dirname "$0")"
dir=$HOME/.config/trine/routes
mkdir -p "$dir"
chmod 700 "$dir"
label=local.trine.private-routes
if [[ "${1:-}" = "--stop" ]];then
    /bin/launchctl remove "$label" 2>/dev/null || :
    exit
fi
bash Trine.command --connect
if test -x /opt/homebrew/bin/openssl;then ssl=/opt/homebrew/bin/openssl;else ssl=openssl;fi
if ! test -s "$dir/service.pem" || ! "$ssl" x509 -in "$dir/service.pem" -checkend 86400 -noout >/dev/null;then
    "$ssl" req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -x509 -nodes -days 90 -subj /CN=trine.localhost -addext 'basicConstraints=critical,CA:FALSE' -addext 'extendedKeyUsage=serverAuth' -addext 'subjectAltName=DNS:*.trine.localhost' -keyout "$dir/service.key.next" -out "$dir/service.pem.next"
    bash Routes.command --stop
    mv "$dir/service.key.next" "$dir/service.key"
    mv "$dir/service.pem.next" "$dir/service.pem"
fi
probe(){
    curl --silent --fail --noproxy '*' --cacert "$dir/service.pem" --connect-timeout 3 --max-time 10 --resolve "$1.trine.localhost:18443:127.0.0.1" "https://$1.trine.localhost:18443/$2" -o /dev/null
}
if ! probe reader healthcheck;then
    nodebin=$(command -v node || true)
    if ! test -x "$nodebin" && test -x /opt/homebrew/bin/node;then nodebin=/opt/homebrew/bin/node;fi
    if ! test -x "$nodebin" && test -x /Applications/ChatGPT.app/Contents/Resources/node;then nodebin=/Applications/ChatGPT.app/Contents/Resources/node;fi
    if ! test -x "$nodebin";then echo "Node 24 is required for private HTTPS";exit 1;fi
    if ! /bin/launchctl list "$label" >/dev/null 2>&1;then
        /bin/launchctl submit -l "$label" -o "$dir/service.log" -e "$dir/service.log" -- "$nodebin" --experimental-strip-types "$PWD/private.mts"
    fi
    sleep 2
fi
for app in reader git site-1 site-2;do
    probe "$app" ""
    echo "Verified https://$app.trine.localhost:18443/"
done
echo "Certificate at $dir/service.pem"
"$ssl" x509 -in "$dir/service.pem" -noout -fingerprint -sha256 -enddate
