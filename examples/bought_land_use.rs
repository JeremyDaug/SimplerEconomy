//! Purchased land-use timing check.
//! Simulates the two orders for a pop that buys non-fresh land-use each day.

use simpler_economy::game::factuals::Factuals;
use simpler_economy::game::pop::{subsistence_options, Pop};

fn main() {
    let factuals = Factuals::load_from_path("data/world").expect("world");
    let land = factuals.land_use().expect("land use good");
    // One run per household of every subsistence option that takes land use.
    let per_household: f64 = subsistence_options(&factuals)
        .iter()
        .flat_map(|process| process.inputs.iter())
        .filter(|input| input.good == land && !input.is_optional())
        .map(|input| input.amount)
        .sum();

    let mut pop = Pop::new(1);
    pop.demographics.household.count = 1.0;
    pop.subsistence_rate = 1.0;
    let need = per_household * pop.demographics.household.count;
    println!("need per day = {need}");

    // Old order: subsistence at start, then "buy", then decay (non-fresh dies).
    let mut old = pop.clone();
    let mut old_full = 0;
    for _ in 0..10 {
        let held = old.holding(69);
        if held + 1e-9 >= need { old_full += 1; }
        old.run_subsistence(&factuals, None);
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
        new.run_subsistence(&factuals, None);
        // decay
        if let Some(row) = new.property.get_mut(&69) {
            let aging = row.quantity - row.fresh;
            row.quantity -= aging * 1.0;
        }
    }
    println!("new order: full_days={new_full}/10");
}
