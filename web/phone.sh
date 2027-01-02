#!/bin/sh
# Builds the page for connected devices into web/phone, a folder for any website with https. After
# `pnpm install`, `pnpm build:phone` runs this.
#
# The page only talks to iroh's public relays. For a server with a relay of its own, build a copy with
# TRINE_RELAY=https://relay.example.org and set `phone_page` in the server's settings to where you put it.
#
# Apps open inside the page when it is built with TRINE_WINDOW=https://apps.example.org, the address of a
# second website with nothing else on it. Put web/window there, at the top and not in a folder. The two
# addresses must differ: that is what keeps an app away from the device's key.
#
# Needs: rustup target add wasm32-unknown-unknown, clang, and wasm-bindgen in the version of Cargo.lock.
set -eu
cd "$(dirname "$0")"

want=$(sed -n '/^name = "wasm-bindgen"$/{n;s/^version = "\(.*\)"$/\1/p;}' ../Cargo.lock)
have=$(wasm-bindgen --version 2>/dev/null || echo "no wasm-bindgen")
if [ "$have" != "wasm-bindgen $want" ]; then
    echo "The page for connected devices needs wasm-bindgen $want, and here is $have. Get it with:" >&2
    echo "  cargo install --locked wasm-bindgen-cli --version $want" >&2
    exit 1
fi
cargo build --locked --profile phone -p trine-phone --target wasm32-unknown-unknown
wasm-bindgen --target web --remove-name-section --remove-producers-section --out-name link --out-dir src/phone/link \
    "${CARGO_TARGET_DIR:-../target}/wasm32-unknown-unknown/phone/trine_phone.wasm"
npx tsc --noEmit --project tsconfig.phone.json
npx vite build --config vite.phone.ts
