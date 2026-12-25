#!/usr/bin/env bash
# Build a portable release of the visualizer.
# Creates a dist/ folder with the binary and data files.
set -e

echo "=== Building Portable Release ==="

cargo build --release --example visualizer

mkdir -p dist
cp target/release/examples/visualizer dist/
cp -r data dist/

echo ""
echo "Portable build ready in dist/"
echo "Run: ./dist/visualizer"
