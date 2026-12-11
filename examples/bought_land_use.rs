//! Purchased land-use timing check.
//! Simulates the two orders for a pop that buys non-fresh land-use each day.

use simpler_economy::game::factuals::Factuals;
use simpler_economy::game::good::{Good, GoodTag};
use simpler_economy::game::pop::Pop;
use simpler_economy::game::pop_property::PopPRow;

fn main() {
    let mut factuals = Factuals::new();
    let use_good = Good {
        id: 69,
        name: "land use".into(),
        class: None,
        decay_rate: 1.0,
        wear_rate: 0.0,
        decay_result: Default::default(),
        mass: 0.0,
        volume: 0.0,
        tags: [GoodTag::LandUse].into_iter().collect(),
        categories: Default::default(),
    };
    factuals.goods.insert(69, use_good);
    factuals.config.pop.subsistence_land = 1.0;

    let mut pop = Pop::new(1);
    pop.demographics.household.count = 1.0;
    pop.subsistence_rate = 1.0;
    let need = pop.land_need(&factuals, 1.0);
    println!("need per day = {need}");

    // Old order: subsistence at start, then "buy", then decay (non-fresh dies).
    let mut old = pop.clone();
    let mut old_full = 0;
    for _ in 0..10 {
        let held = old.holding(69);
        if held + 1e-9 >= need { old_full += 1; }
        old.run_subsistence(&factuals);
        // "buy" non-fresh after subsistence
        old.property.entry(69).or_default().quantity += need;
        // decay: non-fresh dies
        if let Some(row) = old.property.get_mut(&69) {
            let aging = row.quantity - row.fresh;
            row.quantity -= aging * 1.0;
        }
    }
    println!("old order: full_days={old_full}/10");

    // New order: "buy", then subsistence, then decay.
    let mut new = pop.clone();
    let mut new_full = 0;
    for _ in 0..10 {
        // "buy" non-fresh before subsistence
        new.property.entry(69).or_default().quantity += need;
        let held = new.holding(69);
        if held + 1e-9 >= need { new_full += 1; }
        new.run_subsistence(&factuals);
        // decay
        if let Some(row) = new.property.get_mut(&69) {
            let aging = row.quantity - row.fresh;
            row.quantity -= aging * 1.0;
        }
    }
    println!("new order: full_days={new_full}/10");
}
