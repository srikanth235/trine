#!/bin/sh
# Removing keeps the apps' data in /var/lib/trine. Purging, which only deb has, deletes it for good.
if [ -d /run/systemd/system ]; then
    systemctl daemon-reload
fi
# rpm says 0 when the package is gone for good.
if [ "$1" = 0 ] && command -v semanage >/dev/null; then
    semanage fcontext -d '/usr/lib/trine/(trine-runner|prepare-app)' 2>/dev/null || :
fi
if [ "$1" = purge ]; then
    if grep -qF " /var/lib/trine/" /proc/mounts; then
        echo "A disk below /var/lib/trine is still mounted. Refusing to purge it." >&2
        exit 1
    fi
    rm -rf --one-file-system /var/lib/trine /var/lib/trine-door /var/lib/trine-web /run/trine
fi
