#!/usr/bin/env bash
# Compatibility entry point for the portable Bevy client build.
exec "$(dirname "$0")/build-portable-bevy.sh" "$@"
