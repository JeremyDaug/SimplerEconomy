use std::path::PathBuf;
use simpler_economy::game::factuals::Factuals;
use simpler_economy::game::ledger::CoinLedger;
use simpler_economy::game::actors::Actors;
use simpler_economy::playstate::PlayState;

fn main() {
    let root = PathBuf::from("data");
    let mut factuals = Factuals::load_from_path(root.join("world")).expect("world");
    // Minimal scenario load: just goods and processes from firm_tester
    if let Ok(goods) = simpler_economy::game::good::Good::load_from_path(root.join("firm_tester/goods.toml")) {
        for (id, good) in goods { factuals.goods.insert(id, good); }
    }
    let mut state = PlayState {
        factuals,
        market: simpler_economy::game::market::Market::new(1),
        actors: Actors::new(),
        ledger: CoinLedger::default(),
        turn: 0,
        is_paused: false,
        player_pop: None,
        player_firm: None,
    };
    state.market.currencies.push(1);
    // Add a pop and firm with coin to exercise dividends
    let mut pop = simpler_economy::game::pop::Pop::new(1);
    pop.property.insert(1, simpler_economy::game::pop_property::PopPRow::new(100.0));
    let mut firm = simpler_economy::game::firm::Firm::new(1, "test".into());
    firm.property.insert(1, simpler_economy::game::firm::FirmPRow::new().with_quantity(50.0));
    firm.budget.sold_value = 10.0;
    simpler_economy::game::share::mint_for_firm(&mut state.factuals, &mut firm, &mut pop);
    state.market.issue_ownership(simpler_economy::game::market::OwnershipSubject::Firm(1), 1, 1.0);
    state.actors.pops.insert(1, pop);
    state.actors.firms.insert(1, firm);
    state.market.pops.insert(1);
    state.market.firms.insert(1);
    for day in 1..=30 {
        state.advance_turn();
        if let Some(last) = state.ledger.days.last() {
            for (good, flows) in &last.coins {
                if !flows.balances() {
                    println!("FAIL turn {} coin {good} off by {}", day, flows.imbalance());
                    println!("  open {} close {} minted {} destroyed {} decayed {} pruned {}",
                        flows.opening, flows.closing, flows.minted, flows.destroyed, flows.decayed, flows.pruned);
                    return;
                }
            }
        }
    }
    println!("balanced");
}
