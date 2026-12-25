# SimplerEconomy Scripts

Scripts for testers and users to build and run the visualizer.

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

## Requirements

- Rust (installed automatically by setup scripts)
- Linux: curl, build-essential
- Windows: curl (included in Windows 10+)
