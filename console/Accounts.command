#!/bin/bash
set -euo pipefail
echo "Trine private accounts"
echo "1  Forgejo · owner"
echo "2  Mail · owner@trine.home.arpa"
echo "3  Mail · notes@trine.home.arpa"
echo "4  Miniflux · trine"
echo "5  OpenCode · opencode"
read -r -p "Choose a password to copy to your Mac clipboard > " choice
case "$choice" in
  1) account=forgejo ;;
  2) account=owner ;;
  3) account=notes ;;
  4) account=miniflux ;;
  5) account=opencode ;;
  *) exit 2 ;;
esac
ssh -o ForwardAgent=no -o StrictHostKeyChecking=yes -S "$HOME/.ssh/trine-4176.sock" pi@raspberrypi4.local \
  "/home/pi/.local/bin/trine-accounts $account" | pbcopy
echo "Password copied. Paste it in the sign-in form, then copy another item to clear the clipboard."
