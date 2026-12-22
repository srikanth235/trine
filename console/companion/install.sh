#!/bin/bash
set -euo pipefail
umask 077
cd "$(dirname "$0")"
base="$HOME/Library/Application Support/Trine"
name=local.trine.companion
plist="$HOME/Library/LaunchAgents/$name.plist"
user="gui/$(id -u)"
mkdir -p "$base/Automatic" "$HOME/Library/LaunchAgents"
rustc --edition 2024 -O companion.rs -o "$base/companion.next"
cat >"$plist.next" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>$name</string>
<key>ProgramArguments</key><array><string>$base/trine-companion</string></array>
<key>RunAtLoad</key><true/>
<key>StartInterval</key><integer>300</integer>
<key>StandardErrorPath</key><string>$base/Automatic/agent-errors.log</string>
<key>StandardOutPath</key><string>$base/Automatic/agent.log</string>
<key>ProcessType</key><string>Background</string>
<key>Umask</key><integer>63</integer>
</dict></plist>
EOF
plutil -lint "$plist.next"
if launchctl print "$user/$name" >/dev/null 2>&1; then launchctl bootout "$user/$name"; fi
mv "$plist.next" "$plist"
mv "$base/companion.next" "$base/trine-companion"
launchctl bootstrap "$user" "$plist"
launchctl print "$user/$name" | grep -E 'state =|run interval|last exit'

