#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
export PATH="/opt/homebrew/bin:/usr/local/bin:$PATH"
echo "Backing up both Zola sites, Git and local mail. Each running guest will briefly stop in turn."
ssh -t -o ForwardAgent=no -o StrictHostKeyChecking=yes pi@raspberrypi4.local 'sudo -v'
node ../private/backup.mjs backup
echo "The encrypted backup is complete. Store a separate secure copy of ~/.config/trine/recovery.key."
