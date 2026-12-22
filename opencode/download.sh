#!/bin/bash
set -euo pipefail
umask 077
mkdir -p oc
cd oc
name=opencode-linux-arm64.tar.gz
hash=503b9673ef2d38ff0ac9253388b9eb51a239d7d11af2fc8388d9872e0a67bba2
if test ! -f "$name"; then
    curl --fail --show-error --silent -L --retry 2 --max-time 160 "https://github.com/anomalyco/opencode/releases/download/v2.6.6/$name" -o "$name.part"
    echo "$hash  $name.part" | sha256sum -c -
    mv "$name.part" "$name"
fi
echo "$hash  $name" | sha256sum -c -
mkdir -p bin
tar -xzf "$name" -C bin --no-same-owner --no-same-permissions opencode
test -x bin/opencode
