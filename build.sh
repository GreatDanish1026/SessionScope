#!/bin/sh
# Build, test and run SessionScope on Linux (the counterpart of build.ps1).
# Run it inside the ssdev distrobox (see CLAUDE.md); run the results on the host.
#
#   ./build.sh            debug build: the Vulkan layer, the frontend and the Rust app
#   ./build.sh --test     Rust unit tests
#   ./build.sh --release  release build + AppImage under src-tauri/target/release/bundle/appimage
#
# The AppImage's updater artifacts need the signing key (~/.tauri/sessionscope.key, never in the
# repository). Without it the AppImage is built unsigned, with no updater artifacts.
set -eu
cd "$(dirname "$0")"

# npm's default cache may hold entries another container's user owns.
export npm_config_cache="$HOME/.cache/sessionscope-npm"

step() { printf '\033[36m==> %s\033[0m\n' "$1"; }

[ -d node_modules ] || { step "npm install"; npm install; }

case "${1:-}" in
--test)
    step "cargo test"
    cargo test --manifest-path src-tauri/Cargo.toml
    ;;
--release)
    step "Vulkan layer"
    make -C linux-layer
    key="$HOME/.tauri/sessionscope.key"
    if [ -f "$key" ]; then
        step "tauri build (signed)"
        TAURI_SIGNING_PRIVATE_KEY="$(cat "$key")" TAURI_SIGNING_PRIVATE_KEY_PASSWORD="" npx tauri build
    else
        step "tauri build (no signing key: no updater artifacts)"
        npx tauri build --config '{"bundle":{"createUpdaterArtifacts":false}}'
    fi
    ls -l src-tauri/target/release/bundle/appimage/*.AppImage
    ;;
"")
    step "Vulkan layer"
    make -C linux-layer
    step "frontend"
    npm run build
    step "cargo build"
    cargo build --manifest-path src-tauri/Cargo.toml
    ;;
*)
    echo "usage: $0 [--test | --release]" >&2
    exit 2
    ;;
esac
