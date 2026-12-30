# Simpler Economy

Working title. Simpler Economy is a Rust economic simulation and pre-alpha market game with simulated imports and exports, where the player runs a single firm. The repository contains the simulation library, the Bevy game client in [crates/bevy_client](crates/bevy_client), and the visualizer. Both the Bevy client and the visualizer are currently maintained.

The design is [Design_V1_Market_Game.md](Design_V1_Market_Game.md). The build order is [TODO.md](TODO.md). World data is in [data/world](data/world). The load path is described in [docs/handoff/loaders.md](docs/handoff/loaders.md).

## Playing the Bevy game

1. Open [GitHub releases](https://github.com/JeremyDaug/SimplerEconomy/releases/latest).
2. Download `simplereconomy-windows.zip` for Windows or `simplereconomy-linux.tar.gz` for Linux.
3. Extract the entire archive into a folder.
4. Run `bevy_client.exe` on Windows, or `./bevy_client` on Linux, and select **New Game**.

Keep the `data` and `assets` folders in the same folder as the executable. The Linux release requires glibc 2.35 or newer.

## Building and running the Bevy game from source

Install a current [stable Rust toolchain](https://rustup.rs). On Debian or Ubuntu, install the Linux system dependencies:

```bash
sudo apt-get update
sudo apt-get install -y build-essential pkg-config libudev-dev libasound2-dev \
  libx11-dev libxcursor-dev libxrandr-dev libxi-dev \
  libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev \
  libgl1-mesa-dev libvulkan1 mesa-vulkan-drivers xdg-utils
```

From the repository root, build and run the game:

```bash
cargo run -p bevy_client
```

Cargo runs use the source tree's `data` and `assets` folders when those folders are not next to the executable. For a faster game, use a release build:

```bash
cargo run --release -p bevy_client
```

To run an existing release build, use `./scripts/run-bevy.sh` or `scripts\run-bevy.bat`. `./scripts/setup.sh --bevy` and `scripts\setup.bat --bevy` also build the Bevy client during setup.

You can also build a portable Bevy package in `dist-bevy-client/`:

- Linux/macOS: `./scripts/build-portable-bevy.sh`, then `./dist-bevy-client/bevy_client`
- Windows: `scripts\build-portable-bevy.bat`, then `dist-bevy-client\bevy_client.exe`

See [scripts/README.md](scripts/README.md) for all Bevy and visualizer scripts.

### Bevy game screens

- **Title menu**: shows a live simulation in the background and starts a new game.
- **Region Hex**: shows the market and its sectors, with a market ticker and favorites.
- **Market Lens**: a 3D view of traded goods and the actors buying and selling them.
- **Good Details**: prices, supply, demand, and the actors and processes associated with one good.
- **My Firm**: manage production and other firm modules, goods and pricing, and the budget and shares.
- **Foreign Exchange**: view cross-border trade, global and local prices, imports, and exports.
- **Tech Tree**: view technologies and their prerequisites.
- **Actors**: view households, firms, governments, and institutions and their relationships.

The **Report** button prepares a bug report or suggestion as a GitHub issue. You review and send it yourself; the game does not send reports automatically. At startup, the game checks GitHub for a newer release and shows a dismissible notice on the title screen if one is available.

## Running the visualizer

### Setup scripts

Scripts in `scripts/` handle first-time setup and running.

**First-time setup** (checks for Rust, installs if needed, builds, tests, runs):

- Linux/macOS: `./scripts/setup.sh`
- Windows: `scripts\setup.bat`

**Running** (already built):

- Linux/macOS: `./scripts/run.sh`
- Windows: `scripts\run.bat`

**Portable build** (creates `dist/` with binary and data, no source needed):

- Linux/macOS: `./scripts/build-portable.sh` then `./dist/visualizer`
- Windows: `scripts\build-portable.bat` then `dist\visualizer.exe`

### Command line options

```text
cargo run --example visualizer
cargo run --example visualizer -- --config path/to/config.toml
cargo run --example visualizer -- --scenario firm_tester
cargo run --example visualizer -- --check 30
```

- `--config <path>`: use a different config file
- `--scenario <path>`: load a scenario folder (absolute, relative to crate root, or a name under `data/`)
- `--check N`: run N days and print coin imbalances, then exit

### Tests and examples

```text
cargo test --lib
cargo test
cargo run --example pop_tester
cargo run --example firm_tester
cargo run --example coin_check
```

Run the Bevy client tests with `cargo test -p bevy_client`.

Examples in `examples/` include `pop_tester`, `firm_tester`, `coin_check`, `land_use_run`, and the visualizer.
