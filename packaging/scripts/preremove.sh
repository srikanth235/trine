#!/bin/sh
# Before removing, not before upgrading: deb says "remove", rpm says 0.
case "$1" in remove | 0) ;; *) exit 0 ;; esac
if [ -d /run/systemd/system ]; then
    # The engine first, so that it doesn't start an app again.
    systemctl stop trine-engine.service trine-web.service trine-door.service
    systemctl stop 'trine-app@*.service' trine-proxy.service
    systemctl stop 'trine-folder@*.service' 'trine-drive@*.service'
    systemctl reset-failed 'trine-*' 2>/dev/null || :
fi
# Only the privileged helper can establish which loop belongs to Trine.
# Leave a busy or unfamiliar mount and its backing file intact.
if [ -d /var/lib/trine/image-store ] || [ -d /var/lib/trine/apps ]; then
    /usr/bin/trine prepare-images --release || exit 1
fi
systemctl disable --quiet trine-engine.service trine-web.service trine-door.service \
    trine-proxy.service 2>/dev/null || :
