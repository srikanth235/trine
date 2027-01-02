#!/bin/sh
# Disposable Linux host only. Creates service users and, with --apps, pulls real images.
set -eu
cd "$(dirname "$0")/.."
[ "$(id -u)" = 0 ] || { echo 'Run as root on a disposable host.' >&2; exit 1; }
trine=${TRINE:-$PWD/target/debug/trine}
[ -x "$trine" ] || { echo 'Build trine first with cargo build.' >&2; exit 1; }
# Never inherit an existing server, remote key, config, token or socket. Only the way to the internet.
exec env -i HOME=/root PATH="$PATH" TRINE="$trine" TRINE_STANDALONE=1 \
    ${HTTPS_PROXY:+HTTPS_PROXY="$HTTPS_PROXY"} ${NO_PROXY:+NO_PROXY="$NO_PROXY"} \
    ${SSL_CERT_FILE:+SSL_CERT_FILE="$SSL_CERT_FILE"} \
    TRINE_TEST_IMAGE_PRESSURE="${TRINE_TEST_IMAGE_PRESSURE:-}" \
    TRINE_TEST_BACKUP_PRESSURE="${TRINE_TEST_BACKUP_PRESSURE:-}" \
    TRINE_TEST_RELAY="${TRINE_TEST_RELAY:-}" TRINE_ISOLATION="${TRINE_ISOLATION:-auto}" TRINE_TEST_BACKUP="${TRINE_TEST_BACKUP:-}" \
    TRINE_PAGES="${TRINE_PAGES:-$PWD/web/dist}" TRINE_APPS="$PWD/apps" \
    TRINE_PROGRAMS="${TRINE_PROGRAMS:-$PWD/target/debug}" python3 -B tests/trials/standalone.py "$@"
