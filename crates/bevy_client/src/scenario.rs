//! # Example Simulations
//!
//! The example worlds the title screen runs in the background, and the
//! world a New Game starts from.
//!
//! Each example is a scenario folder under `data/`, loaded over
//! `data/world` the same way `examples/firm_tester` loads it, plus a
//! `day_seed` so two examples that share a folder still diverge.

use std::path::{Path, PathBuf};

use rand::SeedableRng;
use simpler_economy::game::actors::Actors;
use simpler_economy::game::config::GameConfig;
use simpler_economy::game::factuals::Factuals;
use simpler_economy::game::ledger::CoinLedger;
use simpler_economy::playstate::PlayState;

// The firm tester's scenario loader reads the scenario TOML format. It is
// included here rather than copied so both stay on one format.
#[path = "../../../examples/firm_tester/load.rs"]
mod load;

/// # Example Sim
///
/// One background example: a display name, the scenario folder, and the
/// market day seed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExampleSim {
    pub name: &'static str,
    pub scenario_dir: &'static str,
    pub day_seed: u64,
}

/// The examples the title screen cycles through, in order.
pub const EXAMPLES: [ExampleSim; 3] = [
    ExampleSim { name: "Market Town", scenario_dir: "firm_tester", day_seed: 1 },
    ExampleSim { name: "Market Town, seed 77", scenario_dir: "firm_tester", day_seed: 77 },
    ExampleSim { name: "Market Town, seed 2026", scenario_dir: "firm_tester", day_seed: 2026 },
];

/// # Data Root
///
/// The repo's `data` folder. Prefers a `data` folder next to the executable
/// so a portable build works without the source tree. Falls back to this
/// crate's manifest folder from the build.
///
/// Returns the `data` folder path.
pub fn data_root() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let next_to_exe = dir.join("data");
            if next_to_exe.is_dir() {
                return next_to_exe;
            }
        }
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data")
}

/// # Load Example
///
/// Stands up the play state for example `index` (taken modulo the number
/// of examples).
///
/// Loads `data/world`, lays the example's scenario folder over it, applies
/// the scenario's `config.toml` when it has one, and sets the market day
/// seed. Returns the play state at turn 0, or the load error text.
pub fn load_example(index: usize) -> Result<PlayState, String> {
    let example = EXAMPLES[index % EXAMPLES.len()];
    let root = data_root();
    let world = root.join("world");
    let mut factuals = Factuals::load_from_path(&world).map_err(|err| format!("load {}: {err}", world.display()))?;
    let scenario = root.join(example.scenario_dir);
    // Move scenario ids and names that the grown world now uses out of the way.
    let scenario = crate::scenario_adapt::adapt_scenario(&scenario, &factuals)?;
    // The loader rejects repeated world names; put them back after it runs.
    let renamed = crate::scenario_adapt::disambiguate_duplicate_names(&mut factuals);
    let loaded = load::load_scenario(&scenario, &mut factuals);
    crate::scenario_adapt::restore_names(&mut factuals, renamed);
    let loaded = loaded.map_err(|err| err.to_string())?;
    let config_path = scenario.join("config.toml");
    if config_path.exists() {
        factuals.config = GameConfig::load_from_path(&config_path).map_err(|err| format!("load {}: {err}", config_path.display()))?;
    }
    factuals.check_buckets().map_err(|err| format!("load {}: {err}", scenario.display()))?;
    for species in loaded.species {
        factuals.species.insert(species.id, species);
    }
    for culture in loaded.cultures {
        factuals.cultures.insert(culture.id, culture);
    }
    let mut actors = Actors::new();
    for pop in loaded.pops {
        actors.pops.insert(pop.id, pop);
    }
    for firm in loaded.firms {
        actors.firms.insert(firm.id, firm);
    }
    let mut market = loaded.market;
    // The day seed picks the market's rng, so examples sharing a folder diverge.
    market.day_seed = example.day_seed;
    market.day_rng = std::sync::Arc::new(std::sync::Mutex::new(rand::rngs::StdRng::seed_from_u64(example.day_seed)));
    Ok(PlayState {
        factuals,
        market,
        actors,
        ledger: CoinLedger::default(),
        turn: 0,
        is_paused: false,
        player_pop: None,
        player_firm: None,
    })
}
