#!/bin/sh
# Before removing, not before upgrading: deb says "remove", rpm says 0.
case "$1" in remove | 0) ;; *) exit 0 ;; esac
if [ -d /run/systemd/system ]; then
    # The engine first, so that it doesn't start an app again.
    systemctl stop trine-engine.service trine-web.service trine-door.service
    systemctl stop 'trine-app@*.service' trine-proxy.service
    systemctl reset-failed 'trine-*' 2>/dev/null || :
fi
systemctl disable --quiet trine-engine.service trine-web.service trine-door.service \
    trine-proxy.service 2>/dev/null || :
