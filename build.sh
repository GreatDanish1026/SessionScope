#!/bin/sh
# Build, test and run SessionScope on Linux (the counterpart of build.ps1).
# Run it inside the ssdev distrobox (see CLAUDE.md); run the results on the host.
#
#   ./build.sh            debug build: the Vulkan layer, the frontend and the Rust app
#   ./build.sh --test     Rust unit tests
#   ./build.sh --release  release build + AppImage under src-tauri/target/release/bundle/appimage
#
# The AppImage's updater artifacts need the signing key (~/.tauri/sessionscope.key, never in the
# repository). Without it the AppImage is built unsigned, with no updater artifacts. With it the
# AppImage, its .sig and latest.json go to release/v<version>; put Windows' latest.json there
# first and the Linux entry is added to it.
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
        step "release files"
        python3 -I - <<'EOF'
# release/v<version>: the AppImage, its signature, and latest.json with a linux-x86_64 entry.
# A latest.json already there (build.ps1's, copied from Windows) keeps its other platforms
# and date, so one file serves both; notes and notes.md always come from CHANGELOG.md.
import json, os, re, shutil, time
version = json.load(open("src-tauri/tauri.conf.json"))["version"]
name = f"SessionScope_{version}_amd64.AppImage"
src = f"src-tauri/target/release/bundle/appimage/{name}"
out = f"release/v{version}"
os.makedirs(out, exist_ok=True)
for f in (src, src + ".sig"):
    shutil.copy2(f, out)
path = os.path.join(out, "latest.json")
log = open("CHANGELOG.md", encoding="utf-8").read()
m = re.search(rf"^## {re.escape(version)}\s*$(.*?)(?=^## |\Z)", log, re.M | re.S)
if not m:
    raise SystemExit(f"CHANGELOG.md has no '## {version}' section")
notes = m.group(1).strip()
open(os.path.join(out, "notes.md"), "w", encoding="utf-8").write(notes)
if os.path.exists(path):
    latest = json.load(open(path, encoding="utf-8-sig"))
    # The notes come from CHANGELOG.md here too: they may have changed since Windows' build.
    latest["notes"] = notes
else:
    latest = {"version": version, "notes": notes,
              "pub_date": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "platforms": {}}
if latest["version"] != version:
    raise SystemExit(f"{path} is for {latest['version']}, not {version}")
latest["platforms"]["linux-x86_64"] = {
    "signature": open(src + ".sig").read().strip(),
    "url": f"https://github.com/GreatDanish1026/SessionScope/releases/download/v{version}/{name}",
}
open(path, "w", encoding="utf-8").write(json.dumps(latest, indent=2, ensure_ascii=False) + "\n")
print(f"Release files: {os.path.abspath(out)} ({', '.join(latest['platforms'])})")
EOF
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
