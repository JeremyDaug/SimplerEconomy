#!/usr/bin/env bash
# Setup script for SimplerEconomy visualizer.
# Checks for Rust, installs if needed, builds, tests, and runs the visualizer.
set -e

echo "=== SimplerEconomy Setup ==="

# Check for Rust
if ! command -v cargo &> /dev/null; then
    echo "Rust not found. Installing via rustup..."
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
    source "$HOME/.cargo/env"
else
    echo "Rust found: $(rustc --version)"
fi

# Ensure cargo is in path
if ! command -v cargo &> /dev/null; then
    echo "Failed to find cargo after install. Please restart your terminal."
    exit 1
fi

echo ""
echo "=== Building ==="
cargo build --release --example visualizer

echo ""
echo "=== Testing ==="
set +e
cargo test --release -- --nocapture
test_result=$?
set -e
if [ $test_result -ne 0 ]; then
    echo ""
    echo "Tests had failures (exit $test_result). Continuing to visualizer..."
fi

echo ""
echo "=== Starting Visualizer ==="
cargo run --release --example visualizer
