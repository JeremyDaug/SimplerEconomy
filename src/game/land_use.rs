//! Baseline land-use from held auctioned land.
//!
//! The Internal process (id 1) turns one unit of auctioned land into one
//! unit of land-use per day at no material cost. Optional inputs can raise
//! the yield later through normal firm planning. This module runs the free
//! baseline for every holder. The output is marked fresh so it survives
//! decay and is available the next day. Next morning subsistence spends held land-use directly.
//! into `land_rented` for the next morning's subsistence. Unsold free
//! land-use is not treated as a cost in the auction valuation.

use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::pop::Pop;

/// # Baseline Pairs
///
/// Every Internal process that takes an auctioned good as capital and
/// outputs a use good. No process id is hardcoded: the pair is whatever
/// the loaded data says. Returns `(capital, use_good, process_id)`,
/// lowest process id first.
pub fn baseline_pairs(factuals: &Factuals) -> Vec<(usize, usize, usize)> {
    use crate::game::process::{InputType, ProcessTag};
    let mut pairs = Vec::new();
    let mut ids: Vec<usize> = factuals.processes.keys().copied().collect();
    ids.sort_unstable();
    for id in ids {
        let process = &factuals.processes[&id];
        if !process.process_tags.iter().any(|t| matches!(t, ProcessTag::Internal)) {
            continue;
        }
        let capital = process.inputs.iter().find(|i| {
            matches!(i.input_type, InputType::Capital)
                && factuals.is_auctioned(i.good)
        });
        let output = process.outputs.first();
        if let (Some(cap), Some(out)) = (capital, output) {
            pairs.push((cap.good, out.good, id));
        }
    }
    pairs
}

/// # Run Baseline Land Use
///
/// Every pop and firm that holds an auctioned capital good receives one
/// unit of its use good per held unit, from the free baseline of the
/// Internal process that turns one into the other. No inputs are spent.
/// The units are marked fresh. Called after normal production so the
/// stream is next-day stock. Pairs come from [`baseline_pairs`]; no
/// process or good id is hardcoded.
pub fn run_baseline(
    factuals: &Factuals,
    market: &crate::game::market::Market,
    pops: &mut [&mut Pop],
    firms: &mut [&mut Firm],
) {
    let pairs = baseline_pairs(factuals);
    for (capital, use_good, process_id) in pairs {
        run_baseline_for(factuals, market, pops, firms, capital, use_good, process_id);
    }
}

/// # Use Pair
///
/// The use good and Internal process an auctioned `capital` good turns
/// into. Discovered from the loaded processes, not from a hardcoded id.
/// Returns the use good and the process id, or `None`.
pub fn use_pair(factuals: &Factuals, capital: usize) -> Option<(usize, usize)> {
    baseline_pairs(factuals)
        .into_iter()
        .find(|(cap, _, _)| *cap == capital)
        .map(|(_, use_good, process)| (use_good, process))
}

/// # Run Baseline For
///
/// The body of [`run_baseline`] for one auctioned `capital` good, its
/// `use_good` and the Internal `process_id` that turns one into the other.
fn run_baseline_for(
    factuals: &Factuals,
    market: &crate::game::market::Market,
    pops: &mut [&mut Pop],
    firms: &mut [&mut Firm],
    capital: usize,
    use_good: usize,
    process_id: usize,
) {
    let Some(process) = factuals.get_process(process_id) else { return; };
    if !process
        .process_tags
        .iter()
        .any(|t| matches!(t, crate::game::process::ProcessTag::Internal))
    {
        return;
    }
    let yield_per = process
        .outputs
        .iter()
        .find(|o| o.good == use_good)
        .map(|o| o.amount)
        .unwrap_or(1.0);
    for pop in pops.iter_mut() {
        let held = pop.holding(capital);
        if held >= 1.0 {
            let made = held.floor() * yield_per;
            let row = pop.property.entry(use_good).or_default();
            row.quantity += made;
            row.produced += made;
            row.fresh += made;
        }
    }
    for firm in firms.iter_mut() {
        let held = firm.holding(capital);
        if held < 1.0 {
            continue;
        }
        let mut mult = 1.0;
        let mut used_optional = false;
        // Stick-or-drop: if the last realized day with an optional lost
        // money relative to the baseline, skip the booster this time.
        let skip = firm.auction_notes.get(&capital).is_some_and(|n| n.using_optional && n.daily < 0.0);
        if !skip {
            let out_price = market.price(use_good);
            for input in process.optional_inputs() {
                if input.good == crate::game::good::TIME || input.good == capital {
                    continue;
                }
                // The member a run takes first, as do_process does: its
                // efficiency scales the slot's effects.
                let member = input.lead_by(|good| firm.holding(good));
                let have = firm.holding(member);
                if have + 1e-9 < input.amount {
                    continue;
                }
                // Ex-ante: extra output must beat the optional cost.
                // Capital is priced at 0. We use a unit price of 1 here as a
                // stand-in; the note carries the real check after the day.
                let extra = input.optional_effects().map(|effects| {
                    effects.iter().map(|e| e.scaled(input.effect_scale(member))).filter_map(|e| match e {
                        crate::game::process::InputEffect::Output(s) => Some(s),
                        _ => None,
                    }).sum::<f64>()
                }).unwrap_or(0.0);
                if extra <= 0.0 {
                    continue;
                }
                // Ex-ante: extra output value must beat the optional cost.
                let opt_cost = if matches!(input.input_type, crate::game::process::InputType::Destroyed | crate::game::process::InputType::Consumed) {
                    input.amount * market.price(member)
                } else { 0.0 };
                if extra * yield_per * out_price <= opt_cost + 1e-9 {
                    continue;
                }
                // Spend the optional and take the boost.
                if let Some(row) = firm.property.get_mut(&member) {
                    let take = input.amount.min(row.quantity);
                    row.quantity -= take;
                    row.consumed += take;
                }
                mult += extra;
                used_optional = true;
            }
        }
        let made = held.floor() * yield_per * mult;
        let row = firm.property.entry(use_good).or_default();
        row.quantity += made;
        row.produced += made;
        row.fresh += made;
        if used_optional {
            firm.auction_notes.entry(capital).or_default().using_optional = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::good::{Good, GoodTag};
    use crate::game::factuals::Factuals;
    use crate::game::pop::Pop;
    use crate::game::pop_property::PopPRow;

    fn world_with_land_use() -> Factuals {
        let mut f = Factuals::new();
        let land = Good {
            id: 1,
            name: "land".into(),
            class: None,
            decay_rate: 0.0,
            wear_rate: 0.0,
            decay_result: Default::default(),
            mass: 0.0,
            volume: 0.0,
            tags: [GoodTag::Auctioned].into_iter().collect(),
            categories: Default::default(),
            storage: Default::default(),
        };
        f.goods.insert(1, land);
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
            storage: Default::default(),
        };
        f.goods.insert(69, use_good);
        use crate::game::process::{Process, ProcessTag, ProcessInput, ProcessOutput, InputType};
        let process = Process::new(1, "land use", 0)
            .with_input(ProcessInput::new(1, 1.0, true, InputType::Capital, false))
            .with_output(ProcessOutput::new(69, 1.0, false));
        let mut process = process;
        process.process_tags.push(ProcessTag::Internal);
        f.processes.insert(1, process);
        f
    }

    #[test]
    fn non_fresh_bought_land_use_is_spent_by_subsistence_before_decay() {
        use crate::game::desire::{DesireTarget, DesireTargetType};
        use crate::game::good::TIME;
        use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput, ProcessTag};
        let mut factuals = world_with_land_use();
        let mut grain = factuals.goods[&1].clone();
        grain.id = 2;
        grain.name = "grain".into();
        grain.tags.clear();
        factuals.goods.insert(2, grain);
        // A land option: a tenth of a household-day and one land use make
        // 5 of good 1.
        let mut farm = Process::new(200, "farm", 0)
            .with_input(ProcessInput::new(TIME, 0.1, false, InputType::Destroyed, false))
            .with_input(ProcessInput::new(69, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(2, 5.0, false));
        farm.process_tags.push(ProcessTag::Subsistence);
        factuals.processes.insert(200, farm);
        let mut pop = Pop::new(1);
        pop.demographics.household.count = 1.0;
        pop.subsistence_rate = 1.0;
        let grant = pop.time_grant(&factuals);
        pop.property.insert(TIME, PopPRow::new(grant));
        pop.desires[0].push(crate::game::desire::Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: crate::game::demographic_source::DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 0,
            target: vec![DesireTarget::new(2, DesireTargetType::Consume, 1.0)],
            amount: 10.0,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: crate::game::scalingfactor::ScalingFactor::Fixed(1.0),
            decay: 0.0,
        });
        // Bought, not fresh.
        pop.property.insert(69, PopPRow::new(2.0));
        pop.run_subsistence(&factuals, None);
        // One run per household takes one land use.
        let left = pop.holding(69);
        assert!((left - 1.0).abs() < 1e-9, "subsistence should have spent non-fresh land-use, left {left}");
        assert!((pop.holding(2) - 5.0).abs() < 1e-9);
    }

    #[test]
    fn land_use_scales_the_bonus_by_the_lead_members_efficiency() {
        use crate::game::firm::FirmPRow;
        use crate::game::market::Market;
        use crate::game::process::{InputEffect, InputType, ProcessInput};
        const TOOL: usize = 70;
        const BIG_TOOL: usize = 71;
        let mut factuals = world_with_land_use();
        let process = factuals.processes.remove(&1).unwrap().with_input(
            ProcessInput::new(TOOL, 1.0, true, InputType::Capital, true)
                .with_bucket(vec![TOOL, BIG_TOOL])
                .with_efficiency(vec![1.0, 1.5])
                .with_optional(InputEffect::Output(0.5)),
        );
        factuals.processes.insert(1, process);
        let mut market = Market::new(1);
        market.set_amv(69, 1.0);
        let made = |held: Option<usize>| {
            let mut firm = Firm::new(1, "owner".into());
            firm.property.insert(1, FirmPRow::new().with_quantity(4.0));
            if let Some(good) = held {
                firm.property.insert(good, FirmPRow::new().with_quantity(1.0));
            }
            let mut firms = vec![&mut firm];
            run_baseline(&factuals, &market, &mut [], &mut firms);
            firm.property[&69].quantity
        };
        // An output bonus of 0.5 counts 0.75 at efficiency 1.5, as a run does.
        assert!((made(None) - 4.0).abs() < 1e-9);
        assert!((made(Some(TOOL)) - 6.0).abs() < 1e-9);
        assert!((made(Some(BIG_TOOL)) - 7.0).abs() < 1e-9);
    }

    #[test]
    fn baseline_marks_fresh_so_it_survives_for_next_subsistence() {
        let factuals = world_with_land_use();
        let mut pop = Pop::new(1);
        pop.property.insert(1, PopPRow::new(3.0)); // holds land
        let mut pops = vec![&mut pop];
        let mut firms: Vec<&mut Firm> = vec![];
        run_baseline(&factuals, &crate::game::market::Market::new(1), &mut pops, &mut firms);
        let row = pop.property.get(&69).expect("land-use made");
        assert!(row.quantity >= 3.0);
        assert!(row.fresh >= 3.0, "baseline must mark fresh");
    }
}
