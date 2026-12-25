# Simpler Economy

Working title. This branch builds V1, the market game: one market with simulated imports and exports, played like an incremental game, where the player runs a single firm. The design is [Design_V1_Market_Game.md](Design_V1_Market_Game.md). The build order is [TODO.md](TODO.md).

This repository is the simulation library. World data is `data/world/goods.toml`, `processes.toml`, and `config.toml`. The load path is [docs/handoff/loaders.md](docs/handoff/loaders.md). There is no game client yet.

```text
cargo test --lib
```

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

Examples in `examples/` include `pop_tester`, `firm_tester`, `coin_check`, `land_use_run`, and the visualizer.
