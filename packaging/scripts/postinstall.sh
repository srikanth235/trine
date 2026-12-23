#!/bin/sh
# After installing and after upgrading. Apps that run are left running.
set -e
systemd-sysusers trine.conf
systemd-tmpfiles --create trine.conf
# Where SELinux is used, what is under /usr/lib doesn't count as a program. Without this the apps'
# VMs run as systemd itself, which may not open /dev/kvm.
if command -v semanage >/dev/null && [ -d /etc/selinux/targeted ]; then
    semanage fcontext -a -t bin_t '/usr/lib/trine/(trine-runner|prepare-app)' 2>/dev/null || :
    restorecon -R /usr/lib/trine || :
fi
# Fails only for a unit that the owner has masked.
systemctl enable --quiet trine-engine.service trine-web.service trine-door.service || :
# Without systemd there is nothing to start now, as in an image being built.
if [ -d /run/systemd/system ]; then
    systemctl daemon-reload
    systemctl try-restart trine-proxy.service
    systemctl restart trine-engine.service trine-web.service trine-door.service
fi
