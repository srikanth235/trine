#!/bin/bash
# Packs the plugin for chat apps in build/packages:
#   trine-plugin.zip  everything in plugin/, for Claude and Codex
#   trine-skill.zip   only the skill, for Grok and ChatGPT, which take one skill at a time
# Both bring the program for the computer that these apps give a chat: Linux on x86_64. It is built to be small,
# because the apps limit what they take. PROGRAM=path packs one that is there already.
set -euo pipefail
cd "$(dirname "$0")/.."
limit=$((25 << 20))

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
cmp plugin/plugin.json plugin/.claude-plugin/plugin.json
if ! grep -qF "\"version\": \"$version\"" plugin/plugin.json; then
    echo "plugin/plugin.json and its copy in .claude-plugin don't say version $version." >&2
    exit 1
fi
if [ -z "${PROGRAM:-}" ]; then
    cargo build --locked --profile small -p trine
    PROGRAM=${CARGO_TARGET_DIR:-target}/small/trine
fi

out=$PWD/build/packages stage=build/plugin
rm -rf "$stage"
mkdir -p "$out" "$stage"
cp -r plugin "$stage/trine-plugin"
cp LICENSE "$stage/trine-plugin/"
skill=$stage/trine-plugin/skills/trine
install -D -m 755 "$PROGRAM" "$skill/scripts/trine"
rm -f "$out/trine-plugin.zip" "$out/trine-skill.zip"
(cd "$stage/trine-plugin" && zip -9qrX "$out/trine-plugin.zip" .)
(cd "$stage/trine-plugin/skills" && zip -9qrX "$out/trine-skill.zip" trine)
size=$(stat -c %s "$skill/scripts/trine")
if [ "$size" -gt "$limit" ]; then
    echo "The program has $size bytes. ChatGPT takes no file above $limit." >&2
    exit 1
fi
ls -lh "$out/trine-plugin.zip" "$out/trine-skill.zip"
