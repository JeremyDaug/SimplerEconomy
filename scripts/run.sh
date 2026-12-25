#!/usr/bin/env bash
# Run the visualizer (assumes already built).
set -e

if [ -f "target/release/examples/visualizer" ]; then
    ./target/release/examples/visualizer "$@"
elif [ -f "visualizer" ]; then
    ./visualizer "$@"
else
    echo "Visualizer not found. Run setup.sh first."
    exit 1
fi
