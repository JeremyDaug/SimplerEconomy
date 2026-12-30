#!/usr/bin/env bash
# Run the built Bevy client (release by default). Pass --debug to run a debug build.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

profile=release
if [ "${1:-}" = "--debug" ]; then
    profile=debug
    shift
fi

# Cargo writes to CARGO_TARGET_DIR when it is set, otherwise to target/.
target_dir="${CARGO_TARGET_DIR:-target}"
exe="$target_dir/$profile/bevy_client"

if [ ! -f "$exe" ]; then
    echo "Bevy client not found at $exe. Build it with:"
    if [ "$profile" = "debug" ]; then
        echo "  cargo build -p bevy_client --bin bevy_client"
    else
        echo "  cargo build --release -p bevy_client --bin bevy_client"
    fi
    exit 1
fi

exec "$exe" "$@"
