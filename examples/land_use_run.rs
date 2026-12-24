//! Short land-use timing check.
//! cargo run --example land_use_run -- 100

use simpler_economy::game::actors::Actors;
use simpler_economy::game::factuals::Factuals;
use simpler_economy::game::ledger::CoinLedger;
use simpler_economy::game::market::Market;
use simpler_economy::game::pop::{InputSource, Pop};
use simpler_economy::game::pop_property::PopPRow;
use simpler_economy::playstate::PlayState;

fn main() {
    let days: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(100);
    let mut factuals = Factuals::load_from_path("data/world").expect("world");
    let mut market = Market::new(1);
    market.currencies.push(1); // grain as principal stand-in
    let mut actors = Actors::new();
    let mut pop = Pop::new(1);
    pop.demographics.household.count = 2.0;
    pop.subsistence_rate = 0.5;
    pop.property.insert(68, PopPRow::new(4.0)); // land
    actors.pops.insert(1, pop);
    market.pops.insert(1);

    let mut state = PlayState {
        factuals,
        market,
        actors,
        ledger: CoinLedger::default(),
        turn: 0,
        is_paused: false,
        player_pop: None,
        player_firm: None,
    };

    let mut full = 0u64;
    let mut starved = 0u64;
    let mut total_held = 0.0;
    for _ in 0..days {
        let held = state.actors.pops.get(&1).map(|p| p.holding(69)).unwrap_or(0.0);
        total_held += held;
        let need = state.actors.pops.get(&1).map(|p| land_need(&state, p)).unwrap_or(0.0);
        if need > 0.0 && held + 1e-9 >= need {
            full += 1;
        } else if need > 0.0 {
            starved += 1;
        }
        state.advance_turn();
    }
    println!(
        "days={days} full_days={full} starved_days={starved} avg_held_at_start={:.2}",
        total_held / days as f64
    );
}

/// Land use the pop's subsistence plan takes today, with land on sale.
fn land_need(state: &PlayState, pop: &Pop) -> f64 {
    let Some(land) = state.factuals.land_use() else { return 0.0 };
    pop.plan_subsistence(&state.factuals, Some(&state.market), pop.subsistence_days(), InputSource::Market)
        .iter()
        .filter_map(|run| state.factuals.get_process(run.process).map(|process| (run, process)))
        .flat_map(|(run, process)| {
            process.inputs.iter().filter(move |input| input.good == land).map(move |input| run.iterations * input.amount)
        })
        .sum()
}
