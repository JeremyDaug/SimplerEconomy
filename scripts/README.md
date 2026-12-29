# SimplerEconomy Scripts

Scripts for testers and users to build and run the visualizer, and to build a portable release of the Bevy client.

## First-time setup

These check for Rust, install it if needed, build, test, and run the visualizer.

- **Linux/macOS**: `./scripts/setup.sh`
- **Windows**: `scripts\setup.bat`

## Running (already built)

- **Linux/macOS**: `./scripts/run.sh`
- **Windows**: `scripts\run.bat`

## Portable build

Creates a `dist/` folder with the binary and data files. No source needed to run.

- **Linux/macOS**: `./scripts/build-portable.sh` then `./dist/visualizer`
- **Windows**: `scripts\build-portable.bat` then `dist\visualizer.exe`

## Bevy client portable build

Creates a `dist-bevy-client/` folder with the binary, the Bevy `assets/` folder, and the `data/` files. No source needed to run. The client looks for `assets/` and `data/` next to the executable first, then falls back to the source folders from the build.

The output folder is `dist-bevy-client/` so it stays separate from the visualizer's `dist/`.

- **Linux/macOS**: `./scripts/build-bevy-client.sh` then `./dist-bevy-client/bevy_client`
- **Windows**: `scripts\build-bevy-client.bat` then `dist-bevy-client\bevy_client.exe`

Both scripts can be run from any folder. They build from the repository root, and they honor `CARGO_TARGET_DIR` when it is set.

## Requirements

- Rust (installed automatically by setup scripts)
- Linux: curl, build-essential
- Windows: curl (included in Windows 10+)
