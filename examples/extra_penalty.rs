//! Show the realized penalty when output exceeds the baseline.
use simpler_economy::game::actors::Actors;
use simpler_economy::game::auction_note::note_streams;
use simpler_economy::game::factuals::Factuals;
use simpler_economy::game::ledger::CoinLedger;
use simpler_economy::game::market::Market;
use simpler_economy::game::pop::Pop;
use simpler_economy::game::pop_property::PopPRow;
use simpler_economy::playstate::PlayState;

fn main() {
    let mut factuals = Factuals::load_from_path("data/world").expect("world");
    let mut market = Market::new(1);
    market.currencies.push(1);
    // Give land-use a price so the note can value it.
    market.set_amv(69, 2.0);

    let mut actors = Actors::new();
    let mut pop = Pop::new(1);
    pop.demographics.household.count = 1.0;
    pop.subsistence_rate = 1.0;
    pop.property.insert(68, PopPRow::new(2.0)); // 2 land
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

    // Day of baseline only.
    state.advance_turn();
    let base_note = state.actors.pops[&1].auction_notes.get(&68).map(|n| n.daily).unwrap_or(0.0);
    let base_share = state.actors.pops[&1].auction_notes.get(&68).map(|n| n.safe_share).unwrap_or(1.0);
    println!("baseline only: daily={base_note:.3} safe_share={base_share:.2}");

    // Inject extra production and some decay, then re-note.
    {
        let pop = state.actors.pops.get_mut(&1).unwrap();
        let row = pop.property.entry(69).or_default();
        row.quantity += 2.0;
        row.produced += 2.0; // extras on top of baseline
        row.lost += 1.0;     // one of them decayed
    }
    let mut pops = std::mem::take(&mut state.actors.pops);
    let mut firms = std::mem::take(&mut state.actors.firms);
    note_streams(&state.market, &state.factuals, &mut pops, &mut firms);
    state.actors.pops = pops;
    state.actors.firms = firms;

    let extra_note = state.actors.pops[&1].auction_notes.get(&68).map(|n| n.daily).unwrap_or(0.0);
    let extra_share = state.actors.pops[&1].auction_notes.get(&68).map(|n| n.safe_share).unwrap_or(1.0);
    println!("with extras + decay: daily={extra_note:.3} safe_share={extra_share:.2}");
}
