# SimplerEconomy Scripts

Scripts for testers and users to build a portable release of the Bevy client.

## Portable build

Creates a `dist-bevy-client/` folder with the binary, the Bevy `assets/` folder, and the `data/` files. No source needed to run. The client looks for `assets/` and `data/` next to the executable first, then falls back to the source folders from the build.

The output folder is `dist-bevy-client/` so it stays separate from the visualizer's `dist/`.

- **Linux/macOS**: `./scripts/build-bevy-client.sh` then `./dist-bevy-client/bevy_client`
- **Windows**: `scripts\build-bevy-client.bat` then `dist-bevy-client\bevy_client.exe`

Both scripts can be run from any folder. They build from the repository root, and they honor `CARGO_TARGET_DIR` when it is set.

## Requirements

- Rust
