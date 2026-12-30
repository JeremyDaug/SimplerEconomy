#!/usr/bin/env bash
# Build a portable Bevy client (release by default). Pass --debug for a debug build.
# Creates dist-bevy-client/ with the executable, data, assets, and LICENSE.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

profile=release
if [ "$#" -eq 1 ] && [ "$1" = "--debug" ]; then
    profile=debug
elif [ "$#" -ne 0 ]; then
    echo "Usage: $0 [--debug]" >&2
    exit 1
fi

echo "=== Building Portable Bevy Client ==="
if [ "$profile" = "debug" ]; then
    cargo build -p bevy_client --bin bevy_client
else
    cargo build --release -p bevy_client --bin bevy_client
fi

# Cargo writes to CARGO_TARGET_DIR when it is set, otherwise to target/.
target_dir="${CARGO_TARGET_DIR:-target}"
exe="$target_dir/$profile/bevy_client"
if [ ! -f "$exe" ]; then
    echo "Bevy client not found at $exe." >&2
    exit 1
fi

out=dist-bevy-client
mkdir -p "$out"
# Replace packaged folders so stale data and assets do not remain.
rm -rf "$out/data" "$out/assets"
cp "$exe" "$out/bevy_client"
chmod +x "$out/bevy_client"
cp -r data "$out/data"
cp -r crates/bevy_client/assets "$out/assets"
cp LICENSE "$out/LICENSE"

echo ""
echo "Portable build ready in $out/"
echo "Run: ./$out/bevy_client"
