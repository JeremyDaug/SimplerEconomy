# SimplerEconomy Scripts

Scripts for building and running both the Bevy game client and the visualizer.

## First-time setup

These check for Rust, install it if needed, build, test, and run the visualizer.

- **Linux/macOS**: `./scripts/setup.sh`
- **Windows**: `scripts\setup.bat`

To also build the Bevy client, pass `--bevy`. Setup still runs the same tests and starts the visualizer afterward.

- **Linux/macOS**: `./scripts/setup.sh --bevy`
- **Windows**: `scripts\setup.bat --bevy`

Install the [Linux system dependencies for Bevy](../README.md#building-and-running-the-bevy-game-from-source) before building the Bevy client on Linux.

## Running the visualizer (already built)

- **Linux/macOS**: `./scripts/run.sh`
- **Windows**: `scripts\run.bat`

## Visualizer portable build

Creates a `dist/` folder with the binary and data files. No source needed to run.

- **Linux/macOS**: `./scripts/build-portable.sh` then `./dist/visualizer`
- **Windows**: `scripts\build-portable.bat` then `dist\visualizer.exe`

Run the visualizer scripts from the repository root.

## Running the Bevy client (already built)

- **Linux/macOS**: `./scripts/run-bevy.sh`
- **Windows**: `scripts\run-bevy.bat`

These run the release build. Build it first with setup using `--bevy`, or with `cargo build --release -p bevy_client --bin bevy_client`.

## Bevy client portable build

Creates a `dist-bevy-client/` folder containing the executable, `data/`, `assets/`, and `LICENSE`, matching the portable builds from CI. No source is needed to run it. Keep `data/` and `assets/` beside the executable. The client looks for these folders next to the executable first, then falls back to the source folders from the build.

`dist-bevy-client/` is separate from the visualizer's `dist/`. Rerunning a Bevy portable build replaces the packaged files.

- **Linux/macOS**: `./scripts/build-portable-bevy.sh` then `./dist-bevy-client/bevy_client`
- **Windows**: `scripts\build-portable-bevy.bat` then `dist-bevy-client\bevy_client.exe`

`build-bevy-client.sh` and `build-bevy-client.bat` remain available as aliases for the corresponding Bevy portable build scripts.

## Bevy debug builds and script options

For development, pass `--debug` to build or run a debug version of the Bevy client:

```bash
./scripts/build-portable-bevy.sh --debug
./scripts/run-bevy.sh --debug
```

On Windows, use `scripts\build-portable-bevy.bat --debug` and `scripts\run-bevy.bat --debug`. The debug portable build replaces the files in the same `dist-bevy-client/` folder.

All Bevy scripts can be run from any folder. They work from the repository root and use `CARGO_TARGET_DIR` when it is set, otherwise `target/`. A relative `CARGO_TARGET_DIR` is resolved from the repository root.

## Requirements

- Rust (installed automatically by setup scripts)
- Linux: curl, build-essential, plus the Bevy system dependencies listed in the [main README](../README.md#building-and-running-the-bevy-game-from-source)
- Windows: curl (included in Windows 10+)
