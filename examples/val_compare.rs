//! Compare auction price path with and without the private note.
//! cargo run --example val_compare -- 100

use simpler_economy::game::actors::Actors;
use simpler_economy::game::factuals::Factuals;
use simpler_economy::game::ledger::CoinLedger;
use simpler_economy::game::market::Market;
use simpler_economy::game::pop::Pop;
use simpler_economy::game::pop_property::PopPRow;
use simpler_economy::playstate::PlayState;

fn run(days: u64, label: &str) -> (f64, f64, u32) {
    let mut factuals = Factuals::load_from_path("data/world").expect("world");
    let mut market = Market::new(1);
    market.currencies.push(1);
    let mut actors = Actors::new();
    // Two pops: one holds land (seller), one holds coin (buyer).
    let mut owner = Pop::new(1);
    owner.demographics.household.count = 2.0;
    owner.subsistence_rate = 0.5;
    owner.property.insert(68, PopPRow::new(4.0));
    owner.property.insert(1, PopPRow::new(50.0));
    actors.pops.insert(1, owner);
    let mut buyer = Pop::new(2);
    buyer.demographics.household.count = 2.0;
    buyer.subsistence_rate = 0.5;
    buyer.property.insert(1, PopPRow::new(200.0));
    actors.pops.insert(2, buyer);
    market.pops.insert(1);
    market.pops.insert(2);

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
    let mut last_price = 0.0;
    let mut last_note = 0.0;
    let mut note_days = 0u32;
    for _ in 0..days {
        state.advance_turn();
        last_price = state.market.price(68);
        if let Some(note) = state.actors.pops.get(&1).and_then(|p| p.auction_notes.get(&68)) {
            last_note = note.daily;
            note_days = note.days;
        }
    }
    println!("{label}: land_price={last_price:.3} owner_note_daily={last_note:.3} note_days={note_days}");
    (last_price, last_note, note_days)
}

fn main() {
    let days: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(100);
    run(days, "with-note");
}
