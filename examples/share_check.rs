use simpler_economy::game::actors::Actors;
use simpler_economy::game::factuals::Factuals;
use simpler_economy::game::firm::Firm;
use simpler_economy::game::ledger::CoinLedger;
use simpler_economy::game::market::Market;
use simpler_economy::game::pop::Pop;
use simpler_economy::game::pop_property::PopPRow;
use simpler_economy::game::share::{self, share_id};
use simpler_economy::playstate::PlayState;

fn main() {
    let mut factuals = Factuals::load_from_path("data/world").expect("world");
    share::ensure_abstract(&mut factuals);
    let mut market = Market::new(1);
    market.currencies.push(1);
    let mut actors = Actors::new();
    let mut owner = Pop::new(1);
    owner.property.insert(1, PopPRow::new(100.0));
    let mut firm = Firm::new(1, "mill".into());
    firm.property.insert(1, simpler_economy::game::firm::FirmPRow::new().with_quantity(50.0));
    share::mint_for_firm(&mut factuals, &mut firm, &mut owner);
    actors.pops.insert(1, owner);
    actors.firms.insert(1, firm);
    market.pops.insert(1);
    market.firms.insert(1);
    let mut state = PlayState { factuals, market, actors, ledger: CoinLedger::default(), turn: 0, is_paused: false, player_pop: None, player_firm: None };
    println!("start: owner {} outstanding {} treasury {}",
        state.actors.pops[&1].holding(share_id(1)),
        state.actors.firms[&1].shares_outstanding,
        state.actors.firms[&1].holding(share_id(1)));
    for day in 1..=5 {
        state.advance_turn();
        println!("day {day}: owner {} outstanding {} treasury {}",
            state.actors.pops[&1].holding(share_id(1)),
            state.actors.firms[&1].shares_outstanding,
            state.actors.firms[&1].holding(share_id(1)));
    }
}
