#!/usr/bin/env bash
# Build a portable release of the Bevy client.
# Creates a dist-bevy-client/ folder with the binary, the Bevy assets, and data files.
set -e

cd "$(dirname "$0")/.."

echo "=== Building Portable Bevy Client ==="

cargo build --release -p bevy_client

# Cargo writes to CARGO_TARGET_DIR when it is set, otherwise to target/.
target_dir="${CARGO_TARGET_DIR:-target}"

out=dist-bevy-client
rm -rf "$out"
mkdir -p "$out"
cp "$target_dir/release/bevy_client" "$out/"
cp -r crates/bevy_client/assets "$out/"
cp -r data "$out/"

echo ""
echo "Portable build ready in $out/"
echo "Run: ./$out/bevy_client"
